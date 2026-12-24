//! Turns winit's window events into the engine's [`Input`] events (ADR 0033).

use achart_draw::Point;
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::keyboard::{self, ModifiersState, PhysicalKey};

use crate::sanitize_scale;

/// Turns a window's winit events into [`Input`]s, in the logical pixels draw commands use.
///
/// winit reports a button press without a position and modifier keys in an event of their own,
/// so the translator keeps the last cursor position and modifiers and adds them to each event.
/// Physical pointer, touch and pixel-scroll coordinates are divided by the window's scale factor
/// (set with [`with_scale_factor`](Self::with_scale_factor) and updated with
/// [`set_scale_factor`](Self::set_scale_factor) on `ScaleFactorChanged`).
/// Use one translator per window and pass it every event the window gets.
#[derive(Clone, Debug)]
pub struct InputTranslator {
    /// Where the cursor last moved to, in logical pixels, or the origin before it has moved.
    cursor: Point,
    /// The modifier keys held, as of the last `ModifiersChanged`.
    modifiers: Modifiers,
    /// Device pixels per logical pixel, always normal and positive.
    scale_factor: f64,
    /// The keys that were down already when the window got the focus, until they come up.
    held_over: Vec<PhysicalKey>,
}

/// What winit says of a key event, besides which key the layout makes of it.
#[derive(Clone, Copy, Debug)]
struct Pressing {
    key: PhysicalKey,
    state: ElementState,
    is_repeat: bool,
    /// Whether winit made the event up because the window got or lost the focus.
    is_synthetic: bool,
}

impl InputTranslator {
    /// A translator that hasn't seen any events, at scale factor `1.0`.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_scale_factor(1.0)
    }

    /// A translator that hasn't seen any events, at `scale_factor`.
    ///
    /// A non-positive, subnormal or non-finite value falls back to `1.0`.
    #[must_use]
    pub const fn with_scale_factor(scale_factor: f64) -> Self {
        Self {
            cursor: Point::new(0.0, 0.0),
            modifiers: Modifiers {
                shift: false,
                control: false,
                alt: false,
                meta: false,
            },
            scale_factor: sanitize_scale(scale_factor),
            held_over: Vec::new(),
        }
    }

    /// The scale factor this translator divides physical coordinates by.
    #[must_use]
    pub const fn scale_factor(&self) -> f64 {
        self.scale_factor
    }

    /// Sets the scale factor this translator divides physical coordinates by, such as when
    /// winit reports `WindowEvent::ScaleFactorChanged`.
    ///
    /// A non-positive, subnormal or non-finite value falls back to `1.0`.
    pub fn set_scale_factor(&mut self, scale_factor: f64) {
        self.scale_factor = sanitize_scale(scale_factor);
    }

    /// The [`Input`] for `event`, or `None` for an event that isn't input, such as a resize,
    /// a change of modifier keys (added to the events after it), or a scale-factor change (which
    /// updates the scale factor used for subsequent events).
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
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                let pressed = Pressing {
                    key: event.physical_key,
                    state: event.state,
                    is_repeat: event.repeat,
                    is_synthetic: *is_synthetic,
                };
                let state = self.key_state(pressed, cfg!(windows));
                Some(self.key(&event.logical_key, &key_without_modifiers(event), state))
            }
            WindowEvent::Focused(false) => {
                // A key that comes up now does so in another window.
                self.held_over.clear();
                None
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers_of(modifiers.state());
                None
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor);
                None
            }
            WindowEvent::Touch(touch) => Some(self.touched(touch.phase, touch.id, touch.location)),
            _ => None,
        }
    }

    fn cursor_moved(&mut self, position: PhysicalPosition<f64>) -> Input {
        self.cursor = point_of(position, self.scale_factor);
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
                let Point { x, y } = point_of(pixels, self.scale_factor);
                WheelDelta::Pixels { x, y }
            }
        };
        Input::Wheel(WheelEvent {
            point: self.cursor,
            delta,
            modifiers: self.modifiers,
        })
    }

    /// The touch event of `finger` at `location`, translated to logical pixels. Touches don't
    /// move the cursor.
    fn touched(
        &self,
        phase: winit::event::TouchPhase,
        finger: u64,
        location: PhysicalPosition<f64>,
    ) -> Input {
        Input::Touch(TouchEvent {
            phase: touch_phase_of(phase),
            finger,
            point: point_of(location, self.scale_factor),
        })
    }

    /// What the user did with a key.
    ///
    /// On Windows and X11 winit reports a press of every key that is down when the window gets the
    /// focus. Nobody pressed it for this window: Enter may have closed a dialog of another one. So
    /// it counts as a key that is held, and so does whatever comes until it is up.
    ///
    /// If `marks_repeats`, as on Windows, a press that isn't marked as a repeat is a new one, whose
    /// release before it went elsewhere. X11 sends the presses of a held key without the mark, so
    /// there such a press is lost until the key comes up.
    fn key_state(&mut self, pressing: Pressing, marks_repeats: bool) -> KeyState {
        let is_new = marks_repeats && !pressing.is_repeat && !pressing.is_synthetic;
        if pressing.state == ElementState::Released || is_new {
            self.held_over.retain(|key| *key != pressing.key);
        }
        match pressing.state {
            ElementState::Released => KeyState::Released,
            ElementState::Pressed => {
                if pressing.is_synthetic {
                    self.held_over.push(pressing.key);
                }
                if pressing.is_repeat || self.held_over.contains(&pressing.key) {
                    KeyState::Repeated
                } else {
                    KeyState::Pressed
                }
            }
        }
    }

    fn key(&self, key: &keyboard::Key, unmodified: &keyboard::Key, state: KeyState) -> Input {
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

/// A position or pixel delta in physical pixels converted to a logical draw-list point.
#[expect(
    clippy::cast_possible_truncation,
    reason = "screen positions fit an f32 to well under a pixel, as draw commands assume"
)]
fn point_of(position: PhysicalPosition<f64>, scale_factor: f64) -> Point {
    Point::new(
        (position.x / scale_factor) as f32,
        (position.y / scale_factor) as f32,
    )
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
        Winit::ContextMenu => NamedKey::ContextMenu,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
