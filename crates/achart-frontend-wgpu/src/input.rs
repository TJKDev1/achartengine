//! Turns winit's window events into the engine's [`Input`] events (ADR 0033).

use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{self, ModifiersState};

/// Turns a window's winit events into [`Input`]s, in the physical pixels the renderer draws in.
///
/// winit reports a button press without a position and modifier keys in an event of their own,
/// so the translator keeps the last cursor position and modifiers and adds them to each event.
/// Use one translator per window and pass it every event the window gets.
#[derive(Clone, Debug)]
pub struct InputTranslator {
    /// Where the cursor last moved to, or the origin before it has moved.
    cursor: Point,
    /// The modifier keys held, as of the last `ModifiersChanged`.
    modifiers: Modifiers,
}

impl InputTranslator {
    /// A translator that hasn't seen any events.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            cursor: Point::new(0.0, 0.0),
            modifiers: Modifiers {
                shift: false,
                control: false,
                alt: false,
                meta: false,
            },
        }
    }

    /// The [`Input`] for `event`, or `None` for an event that isn't input, such as a resize,
    /// and for a change of modifier keys, which the translator adds to the events after it.
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "winit's `WindowEvent` has many events that aren't input, and more can come"
    )]
    pub fn translate(&mut self, event: &WindowEvent) -> Option<Input> {
        match event {
            WindowEvent::CursorMoved { position, .. } => Some(self.cursor_moved(*position)),
            WindowEvent::CursorLeft { .. } => Some(self.pointer(PointerAction::Left)),
            WindowEvent::MouseInput { state, button, .. } => {
                Some(self.mouse_button(*state, *button))
            }
            WindowEvent::MouseWheel { delta, .. } => Some(self.wheel(*delta)),
            WindowEvent::KeyboardInput { event, .. } => Some(self.key(
                &event.logical_key,
                &key_without_modifiers(event),
                event.state,
                event.repeat,
            )),
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers_of(modifiers.state());
                None
            }
            WindowEvent::Touch(touch) => Some(touched(touch.phase, touch.id, touch.location)),
            _ => None,
        }
    }

    fn cursor_moved(&mut self, position: PhysicalPosition<f64>) -> Input {
        self.cursor = point_of(position);
        self.pointer(PointerAction::Moved)
    }

    fn mouse_button(&self, state: ElementState, button: MouseButton) -> Input {
        let button = button_of(button);
        self.pointer(match state {
            ElementState::Pressed => PointerAction::Pressed(button),
            ElementState::Released => PointerAction::Released(button),
        })
    }

    fn pointer(&self, action: PointerAction) -> Input {
        Input::Pointer(PointerEvent {
            action,
            point: self.cursor,
            modifiers: self.modifiers,
        })
    }

    fn wheel(&self, delta: MouseScrollDelta) -> Input {
        let delta = match delta {
            MouseScrollDelta::LineDelta(x, y) => WheelDelta::Lines { x, y },
            MouseScrollDelta::PixelDelta(pixels) => {
                let Point { x, y } = point_of(pixels);
                WheelDelta::Pixels { x, y }
            }
        };
        Input::Wheel(WheelEvent {
            point: self.cursor,
            delta,
            modifiers: self.modifiers,
        })
    }

    fn key(
        &self,
        key: &keyboard::Key,
        unmodified: &keyboard::Key,
        state: ElementState,
        repeat: bool,
    ) -> Input {
        let state = match (state, repeat) {
            (ElementState::Pressed, false) => KeyState::Pressed,
            (ElementState::Pressed, true) => KeyState::Repeated,
            (ElementState::Released, _) => KeyState::Released,
        };
        Input::Key(KeyEvent {
            key: key_of(key),
            unmodified: key_of(unmodified),
            state,
            modifiers: self.modifiers,
        })
    }
}

impl Default for InputTranslator {
    fn default() -> Self {
        Self::new()
    }
}

/// A position in physical pixels as a draw-list point.
#[expect(
    clippy::cast_possible_truncation,
    reason = "screen positions fit an f32 to well under a pixel, as draw commands assume"
)]
fn point_of(position: PhysicalPosition<f64>) -> Point {
    Point::new(position.x as f32, position.y as f32)
}

/// The touch event of `finger` at `location`. Touches don't move the cursor.
fn touched(phase: winit::event::TouchPhase, finger: u64, location: PhysicalPosition<f64>) -> Input {
    Input::Touch(TouchEvent {
        phase: touch_phase_of(phase),
        finger,
        point: point_of(location),
    })
}

fn modifiers_of(state: ModifiersState) -> Modifiers {
    Modifiers {
        shift: state.shift_key(),
        control: state.control_key(),
        alt: state.alt_key(),
        meta: state.super_key(),
    }
}

fn button_of(button: MouseButton) -> Button {
    match button {
        MouseButton::Left => Button::Primary,
        MouseButton::Right => Button::Secondary,
        MouseButton::Middle => Button::Middle,
        MouseButton::Back => Button::Back,
        MouseButton::Forward => Button::Forward,
        MouseButton::Other(number) => Button::Other(number),
    }
}

fn touch_phase_of(phase: winit::event::TouchPhase) -> TouchPhase {
    match phase {
        winit::event::TouchPhase::Started => TouchPhase::Started,
        winit::event::TouchPhase::Moved => TouchPhase::Moved,
        winit::event::TouchPhase::Ended => TouchPhase::Ended,
        winit::event::TouchPhase::Cancelled => TouchPhase::Cancelled,
    }
}

/// The key `event` names with no modifier held, which winit reports on the desktop platforms
/// only. Keep the `cfg` in step with the fallback's below.
#[cfg(any(
    windows,
    target_os = "macos",
    all(
        unix,
        not(target_vendor = "apple"),
        not(target_os = "android"),
        not(target_os = "emscripten")
    )
))]
fn key_without_modifiers(event: &winit::event::KeyEvent) -> keyboard::Key {
    use winit::platform::modifier_supplement::KeyEventExtModifierSupplement as _;
    event.key_without_modifiers()
}

/// The logical key, on a platform where winit doesn't report the key without modifiers. A
/// shortcut there matches the typed key, as `KeyEvent::unmodified` documents.
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(
        unix,
        not(target_vendor = "apple"),
        not(target_os = "android"),
        not(target_os = "emscripten")
    )
)))]
fn key_without_modifiers(event: &winit::event::KeyEvent) -> keyboard::Key {
    event.logical_key.clone()
}

/// The engine's name for `key`. Dead keys, which only start a composed character, and keys
/// [`NamedKey`] has no name for are [`Key::Other`].
fn key_of(key: &keyboard::Key) -> Key {
    match key {
        keyboard::Key::Named(named) => named_key_of(*named).map_or(Key::Other, Key::Named),
        keyboard::Key::Character(text) => Key::Character(text.as_str().into()),
        keyboard::Key::Unidentified(_) | keyboard::Key::Dead(_) => Key::Other,
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "winit names hundreds of keys, and the engine names the ones charts use"
)]
fn named_key_of(key: keyboard::NamedKey) -> Option<NamedKey> {
    use keyboard::NamedKey as Winit;
    Some(match key {
        Winit::Enter => NamedKey::Enter,
        Winit::Escape => NamedKey::Escape,
        Winit::Tab => NamedKey::Tab,
        Winit::Space => NamedKey::Space,
        Winit::Backspace => NamedKey::Backspace,
        Winit::Delete => NamedKey::Delete,
        Winit::ArrowLeft => NamedKey::ArrowLeft,
        Winit::ArrowRight => NamedKey::ArrowRight,
        Winit::ArrowUp => NamedKey::ArrowUp,
        Winit::ArrowDown => NamedKey::ArrowDown,
        Winit::Home => NamedKey::Home,
        Winit::End => NamedKey::End,
        Winit::PageUp => NamedKey::PageUp,
        Winit::PageDown => NamedKey::PageDown,
        Winit::Shift => NamedKey::Shift,
        Winit::Control => NamedKey::Control,
        Winit::Alt => NamedKey::Alt,
        Winit::Super | Winit::Meta => NamedKey::Meta,
        Winit::F1 => NamedKey::F1,
        Winit::F2 => NamedKey::F2,
        Winit::F3 => NamedKey::F3,
        Winit::F4 => NamedKey::F4,
        Winit::F5 => NamedKey::F5,
        Winit::F6 => NamedKey::F6,
        Winit::F7 => NamedKey::F7,
        Winit::F8 => NamedKey::F8,
        Winit::F9 => NamedKey::F9,
        Winit::F10 => NamedKey::F10,
        Winit::F11 => NamedKey::F11,
        Winit::F12 => NamedKey::F12,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
