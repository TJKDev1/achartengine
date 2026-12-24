//! Which presses and keys still give a panel a request for an order (ADR 0105).

use achart_abi::panel::Event;
use achart_draw::input::{Button, Input, Key, KeyState, PointerAction, TextEvent, TouchPhase};
use alloc::vec::Vec;

/// What the user holds down in a panel. Each gives the panel one request, whatever else is down,
/// from the event in which it goes down to the one in which it comes up.
///
/// The host counts here before the plugin sees the event, so nothing the plugin does changes it.
#[derive(Debug, Default)]
pub(crate) struct Presses {
    /// What is down, and whether it still has its request.
    held: Vec<(Held, bool)>,
    /// What the event the panel handles now belongs to.
    now: Option<Held>,
}

/// Something the user holds down.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Held {
    /// The primary button of the mouse or pen. The others ask for nothing.
    Primary,
    /// A finger, by its id.
    Finger(u64),
    /// A key, as the layout gives it with no modifier held, which stays the same if a modifier
    /// comes up before the key does.
    Key(Key),
}

/// What an event does to what is held.
enum Step {
    /// It goes down, so this is a new press.
    Down(Held),
    /// It moves while it is down.
    Moves(Held),
    /// It comes up. The event still belongs to the press.
    Up(Held),
    /// It is taken away, with its request.
    Gone(Held),
    /// Nothing the panel held before counts any more.
    AllGone,
    /// The event belongs to no press.
    None,
}

impl Presses {
    /// Takes in `event`, which the panel handles next. Call [`end`](Self::end) after it.
    pub(crate) fn begin(&mut self, event: &Event) {
        self.now = match step(event) {
            Step::Down(held) => {
                self.held.retain(|(own, _)| *own != held);
                self.held.push((held.clone(), true));
                Some(held)
            }
            Step::Moves(held) | Step::Up(held) => Some(held),
            Step::Gone(held) => {
                self.held.retain(|(own, _)| *own != held);
                None
            }
            Step::AllGone => {
                self.held.clear();
                None
            }
            Step::None => None,
        };
    }

    /// Ends the event `event`, after which what came up in it is no longer held.
    pub(crate) fn end(&mut self, event: &Event) {
        self.now = None;
        if let Step::Up(held) = step(event) {
            self.held.retain(|(own, _)| *own != held);
        }
    }

    /// Uses up the request of the press the panel handles now, and returns whether it had one.
    pub(crate) fn spend(&mut self) -> bool {
        let Self { held, now } = self;
        held.iter_mut()
            .find(|(own, _)| Some(own) == now.as_ref())
            .is_some_and(|(_, has_request)| core::mem::take(has_request))
    }
}

fn step(event: &Event) -> Step {
    match event {
        Event::Input(Input::Pointer(pointer)) => match pointer.action {
            PointerAction::Pressed(Button::Primary) => Step::Down(Held::Primary),
            PointerAction::Released(Button::Primary) => Step::Up(Held::Primary),
            PointerAction::Moved => Step::Moves(Held::Primary),
            PointerAction::Pressed(
                Button::Secondary
                | Button::Middle
                | Button::Back
                | Button::Forward
                | Button::Other(_),
            )
            | PointerAction::Released(
                Button::Secondary
                | Button::Middle
                | Button::Back
                | Button::Forward
                | Button::Other(_),
            )
            | PointerAction::Left => Step::None,
        },
        Event::Input(Input::Touch(touch)) => {
            let finger = Held::Finger(touch.finger);
            match touch.phase {
                TouchPhase::Started => Step::Down(finger),
                TouchPhase::Moved => Step::Moves(finger),
                TouchPhase::Ended => Step::Up(finger),
                TouchPhase::Cancelled => Step::Gone(finger),
            }
        }
        Event::Input(Input::Key(event)) => {
            let key = Held::Key(event.unmodified.clone());
            match event.state {
                KeyState::Pressed => Step::Down(key),
                // A held key is one press, however often the platform repeats it.
                KeyState::Repeated => Step::None,
                KeyState::Released => Step::Up(key),
            }
        }
        Event::Input(Input::Wheel(_)) => Step::None,
        Event::Text(TextEvent::FocusLost) => Step::AllGone,
        Event::Text(TextEvent::FocusGained | TextEvent::Preedit { .. } | TextEvent::Commit(_)) => {
            Step::None
        }
    }
}

#[cfg(test)]
mod tests;
