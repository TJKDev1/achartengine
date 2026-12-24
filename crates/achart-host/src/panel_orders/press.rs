//! Which presses and keys still give a panel a request for an order (ADR 0105).

use achart_abi::panel::Event;
use achart_draw::input::{
    Button, Input, Key, KeyState, NamedKey, PointerAction, TextEvent, TouchPhase,
};
use alloc::vec::Vec;

/// What the user holds down in a panel. Each gives the panel one request, whatever else is down,
/// from the event in which it goes down to the one in which it comes up.
///
/// The host counts here before the plugin sees the event, so nothing the plugin does changes it.
#[derive(Debug, Default)]
pub(super) struct Presses {
    held: Vec<Press>,
    /// What the event the panel handles now belongs to, if it belongs to a press.
    now: Option<Now>,
}

#[derive(Debug)]
struct Press {
    source: Source,
    /// Whether the panel hasn't used its request yet.
    has_request: bool,
}

/// The press an event belongs to.
#[derive(Debug)]
struct Now {
    source: Source,
    /// Whether the press ends with the event.
    comes_up: bool,
}

/// Something the user can hold down.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    /// The primary button of the mouse or pen. The others ask for nothing.
    Primary,
    /// A finger, by its id.
    Finger(u64),
    /// A key, as the layout gives it with no modifier held, which stays the same if a modifier
    /// comes up before the key does.
    Key(Key),
}

/// What an event means for a press.
enum Step {
    /// It goes down, so this is a new press.
    Down(Source),
    /// It moves while it is down, if it is down.
    Moves(Source),
    /// It comes up. The event still belongs to the press.
    Up(Source),
    /// The press ends without an event of its own, and its request is gone.
    Gone(Source),
    /// Every press ends that way.
    AllGone,
}

impl Presses {
    /// Takes in `event`, which the panel handles next. Call [`end`](Self::end) after it.
    pub(super) fn begin(&mut self, event: &Event) {
        self.now = None;
        let (source, comes_up) = match step(event) {
            None => return,
            Some(Step::AllGone) => return self.clear(),
            Some(Step::Gone(source)) => return self.forget(&source),
            Some(Step::Down(source)) => {
                // The host may have missed a release, so a second press starts anew.
                self.forget(&source);
                self.held.push(Press {
                    source: source.clone(),
                    has_request: true,
                });
                (source, false)
            }
            Some(Step::Moves(source)) => (source, false),
            Some(Step::Up(source)) => (source, true),
        };
        self.now = Some(Now { source, comes_up });
    }

    /// Ends the event, after which what came up in it is no longer held.
    pub(super) fn end(&mut self) {
        if let Some(now) = self.now.take()
            && now.comes_up
        {
            self.forget(&now.source);
        }
    }

    /// Uses up the request of the press the panel handles now, and returns whether it had one.
    pub(super) fn spend(&mut self) -> bool {
        let Self { held, now } = self;
        let source = now.as_ref().map(|now| &now.source);
        held.iter_mut()
            .find(|press| Some(&press.source) == source)
            .is_some_and(|press| core::mem::take(&mut press.has_request))
    }

    /// Ends every press, so what is held now gives no request until it goes down again.
    pub(super) fn clear(&mut self) {
        self.held.clear();
    }

    fn forget(&mut self, source: &Source) {
        self.held.retain(|press| press.source != *source);
    }
}

/// What `event` means for a press, or `None` if it belongs to none.
fn step(event: &Event) -> Option<Step> {
    match event {
        Event::Input(Input::Pointer(pointer)) => match pointer.action {
            PointerAction::Pressed(Button::Primary) => Some(Step::Down(Source::Primary)),
            PointerAction::Released(Button::Primary) => Some(Step::Up(Source::Primary)),
            PointerAction::Moved => Some(Step::Moves(Source::Primary)),
            // While the host holds the pointer for a drag, the panel hears of it outside its area
            // too. So a pointer that leaves is one whose release the panel may never hear, and
            // without this any later hover would count as part of the press.
            PointerAction::Left => Some(Step::Gone(Source::Primary)),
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
            ) => None,
        },
        Event::Input(Input::Touch(touch)) => {
            let finger = Source::Finger(touch.finger);
            Some(match touch.phase {
                TouchPhase::Started => Step::Down(finger),
                TouchPhase::Moved => Step::Moves(finger),
                TouchPhase::Ended => Step::Up(finger),
                TouchPhase::Cancelled => Step::Gone(finger),
            })
        }
        Event::Input(Input::Key(event)) if is_part_of_a_chord(&event.unmodified) => None,
        Event::Input(Input::Key(event)) => {
            let key = Source::Key(event.unmodified.clone());
            match event.state {
                KeyState::Pressed => Some(Step::Down(key)),
                // A repeat can't ask, not even with the key's unused request: nobody presses
                // anything at that moment, and a key held by accident would order.
                KeyState::Repeated => None,
                KeyState::Released => Some(Step::Up(key)),
            }
        }
        Event::Text(TextEvent::FocusLost) => Some(Step::AllGone),
        Event::Input(Input::Wheel(_))
        | Event::Text(TextEvent::FocusGained | TextEvent::Preedit { .. } | TextEvent::Commit(_)) => {
            None
        }
    }
}

/// Whether `key` is one the user holds to change what another does, so that ⌘ with Enter is one
/// press and not two. A key the engine has no name for may be one too, such as `AltGr`.
fn is_part_of_a_chord(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Meta)
            | Key::Other
    )
}

#[cfg(test)]
mod tests;
