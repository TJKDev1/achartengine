//! The page's input, the fields of its DOM events as plain values, as the engine's input
//! (ADR 0068). Points are CSS pixels from the canvas's top-left corner.

use achart_web::Point;
use achart_web::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TouchEvent, TouchPhase, WheelDelta, WheelEvent,
};

/// How many lines a page-sized scroll, `deltaMode` 2, counts as (ADR 0068).
const LINES_PER_PAGE: f64 = 3.0;

/// The modifier keys held, from the bits a page passes: 1 for Shift, 2 for Control, 4 for Alt
/// and 8 for Meta, read from the event's `shiftKey`, `ctrlKey`, `altKey` and `metaKey`.
pub(crate) fn modifiers(bits: u32) -> Modifiers {
    Modifiers {
        shift: bits & 1 != 0,
        control: bits & 2 != 0,
        alt: bits & 4 != 0,
        meta: bits & 8 != 0,
    }
}

/// The point `x`, `y` in CSS pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a point on a canvas needs far less than an f32's precision"
)]
pub(crate) fn point(x: f64, y: f64) -> Point {
    Point {
        x: x as f32,
        y: y as f32,
    }
}

/// A mouse's or a pen's pointer event. `action` is `"move"`, `"down"`, `"up"` or `"leave"`,
/// and `button` the DOM's `button`, which only a press and a release read.
///
/// # Errors
///
/// A message for the page if `action` is none of those.
pub(crate) fn pointer(
    action: &str,
    button: i32,
    point: Point,
    modifiers: Modifiers,
) -> Result<Input, String> {
    let action = match action {
        "move" => PointerAction::Moved,
        "down" => PointerAction::Pressed(button_of(button)),
        "up" => PointerAction::Released(button_of(button)),
        "leave" => PointerAction::Left,
        other => return Err(format!("`{other}` isn't a pointer action")),
    };
    Ok(Input::Pointer(PointerEvent {
        action,
        point,
        modifiers,
    }))
}

/// A finger's event. `phase` is `"start"`, `"move"`, `"end"` or `"cancel"`, and `finger` the
/// DOM's `pointerId`.
///
/// # Errors
///
/// A message for the page if `phase` is none of those.
pub(crate) fn touch(phase: &str, finger: u32, point: Point) -> Result<Input, String> {
    let phase = match phase {
        "start" => TouchPhase::Started,
        "move" => TouchPhase::Moved,
        "end" => TouchPhase::Ended,
        "cancel" => TouchPhase::Cancelled,
        other => return Err(format!("`{other}` isn't a touch phase")),
    };
    Ok(Input::Touch(TouchEvent {
        phase,
        finger: u64::from(finger),
        point,
    }))
}

/// A scroll of the DOM's `deltaX` and `deltaY` in its `deltaMode`: 0 for pixels, 1 for lines,
/// and 2 for pages, which count as 3 lines each.
///
/// # Errors
///
/// A message for the page if `mode` is none of those.
pub(crate) fn wheel(
    mode: u32,
    (dx, dy): (f64, f64),
    point: Point,
    modifiers: Modifiers,
) -> Result<Input, String> {
    let delta = match mode {
        0 => WheelDelta::Pixels {
            x: engine_delta(dx, 1.0),
            y: engine_delta(dy, 1.0),
        },
        1 => WheelDelta::Lines {
            x: engine_delta(dx, 1.0),
            y: engine_delta(dy, 1.0),
        },
        2 => WheelDelta::Lines {
            x: engine_delta(dx, LINES_PER_PAGE),
            y: engine_delta(dy, LINES_PER_PAGE),
        },
        other => return Err(format!("{other} isn't a wheel delta mode")),
    };
    Ok(Input::Wheel(WheelEvent {
        point,
        delta,
        modifiers,
    }))
}

/// A key event. `state` is `"down"`, `"repeat"` or `"up"`; `key` is the DOM's `key`, and
/// `unmodified` the key the layout gives with no modifier held, or `key` where the page can't
/// tell.
///
/// # Errors
///
/// A message for the page if `state` is none of those.
pub(crate) fn key(
    state: &str,
    key: &str,
    unmodified: &str,
    modifiers: Modifiers,
) -> Result<Input, String> {
    let state = match state {
        "down" => KeyState::Pressed,
        "repeat" => KeyState::Repeated,
        "up" => KeyState::Released,
        other => return Err(format!("`{other}` isn't a key state")),
    };
    Ok(Input::Key(KeyEvent {
        key: key_of(key),
        unmodified: key_of(unmodified),
        state,
        modifiers,
    }))
}

/// The engine's delta for the DOM's `delta`, which counts `lines_each` lines or pixels per
/// unit: negated, since a DOM delta is positive where the engine's is negative.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a scroll needs far less than an f32's precision"
)]
fn engine_delta(delta: f64, lines_each: f64) -> f32 {
    (-delta * lines_each) as f32
}

/// The button the DOM's `button` numbers.
fn button_of(button: i32) -> Button {
    match button {
        0 => Button::Primary,
        1 => Button::Middle,
        2 => Button::Secondary,
        3 => Button::Back,
        4 => Button::Forward,
        other => Button::Other(u16::try_from(other).unwrap_or(u16::MAX)),
    }
}

/// The key the DOM's `key` value names.
///
/// A DOM key value is either a name, such as `ArrowLeft` or `F1`, made of two or more ASCII
/// letters and digits, or the text the key types, such as `a`, `+` or `é`. A name the engine
/// has no key for is [`Key::Other`].
fn key_of(key: &str) -> Key {
    if let Some(named) = named_key(key) {
        return Key::Named(named);
    }
    let is_name = key.len() > 1 && key.bytes().all(|byte| byte.is_ascii_alphanumeric());
    if is_name || key.is_empty() {
        Key::Other
    } else {
        Key::Character(key.to_owned())
    }
}

/// The engine's named key for the DOM's `key` value, if it has one.
fn named_key(key: &str) -> Option<NamedKey> {
    let named = match key {
        "Enter" => NamedKey::Enter,
        "Escape" => NamedKey::Escape,
        "Tab" => NamedKey::Tab,
        " " => NamedKey::Space,
        "Backspace" => NamedKey::Backspace,
        "Delete" => NamedKey::Delete,
        "ArrowLeft" => NamedKey::ArrowLeft,
        "ArrowRight" => NamedKey::ArrowRight,
        "ArrowUp" => NamedKey::ArrowUp,
        "ArrowDown" => NamedKey::ArrowDown,
        "Home" => NamedKey::Home,
        "End" => NamedKey::End,
        "PageUp" => NamedKey::PageUp,
        "PageDown" => NamedKey::PageDown,
        "Shift" => NamedKey::Shift,
        "Control" => NamedKey::Control,
        "Alt" => NamedKey::Alt,
        "Meta" => NamedKey::Meta,
        "F1" => NamedKey::F1,
        "F2" => NamedKey::F2,
        "F3" => NamedKey::F3,
        "F4" => NamedKey::F4,
        "F5" => NamedKey::F5,
        "F6" => NamedKey::F6,
        "F7" => NamedKey::F7,
        "F8" => NamedKey::F8,
        "F9" => NamedKey::F9,
        "F10" => NamedKey::F10,
        "F11" => NamedKey::F11,
        "F12" => NamedKey::F12,
        _ => return None,
    };
    Some(named)
}

#[cfg(test)]
mod tests;
