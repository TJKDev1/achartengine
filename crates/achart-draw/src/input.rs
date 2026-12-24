//! Input events a frontend sends the host: pointer, wheel, key and touch (ADR 0033).
//!
//! Positions are in the same pixels as draw commands, from the top left of the surface with y
//! growing downward, so a host can hit-test an event against the shapes it drew without
//! converting it. A frontend turns its platform's events into these, and the host decides what
//! they mean: pan, zoom, move the crosshair or drag a drawing's handle.
//!
//! Text entry goes through the input method, whose events ADR 0009 describes; a [`KeyEvent`]
//! is for shortcuts and edit keys.

use alloc::string::String;

use crate::Point;

/// One input event from a frontend.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// The mouse or a pen moved, was pressed or released, or left the surface.
    Pointer(PointerEvent),
    /// A wheel or touchpad scrolled.
    Wheel(WheelEvent),
    /// A key went down, repeated or came up.
    Key(KeyEvent),
    /// A finger touched, moved on or left the surface.
    Touch(TouchEvent),
}

/// A mouse or pen event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    /// What happened.
    pub action: PointerAction,
    /// Where the pointer is. After [`PointerAction::Left`], where it last was on the surface.
    pub point: Point,
    /// The modifier keys held at the time.
    pub modifiers: Modifiers,
}

/// What a pointer did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerAction {
    /// It moved to [`PointerEvent::point`].
    Moved,
    /// A button went down.
    Pressed(Button),
    /// A button came up.
    Released(Button),
    /// It left the surface.
    Left,
}

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// The main button, usually the left one.
    Primary,
    /// The button that opens context menus, usually the right one.
    Secondary,
    /// The middle button or wheel click.
    Middle,
    /// The side button that goes back.
    Back,
    /// The side button that goes forward.
    Forward,
    /// Any other button, by the platform's number for it.
    Other(u16),
}

/// A scroll from a mouse wheel or a touchpad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelEvent {
    /// Where the pointer was, which a zoom keeps still.
    pub point: Point,
    /// How far it scrolled.
    pub delta: WheelDelta,
    /// The modifier keys held at the time.
    pub modifiers: Modifiers,
}

/// How far a scroll went, signed by which way the content moves: positive `y` moves it down, as
/// turning the wheel away from the user does, and positive `x` moves it right. These are winit's
/// signs; a browser frontend negates the DOM's `deltaX` and `deltaY`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelDelta {
    /// Lines or notches, as a mouse wheel reports them.
    Lines {
        /// Notches, positive when the content moves right.
        x: f32,
        /// Notches, positive when the content moves down.
        y: f32,
    },
    /// Pixels, as a touchpad reports them.
    Pixels {
        /// Pixels the content moves right.
        x: f32,
        /// Pixels the content moves down.
        y: f32,
    },
}

/// A key event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// The key, after the keyboard layout has been applied.
    pub key: Key,
    /// The key the layout gives with no modifier held, such as `1` where `key` is `!` for
    /// Shift+1 on a US layout. Shortcuts match it, so that a chord names a key the same way
    /// whichever modifiers it adds (ADR 0056). A platform that doesn't report it gives `key`.
    pub unmodified: Key,
    /// Whether it went down, repeated or came up.
    pub state: KeyState,
    /// The modifier keys held at the time.
    pub modifiers: Modifiers,
}

/// A key, as the keyboard layout names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A key with a name, such as Escape or an arrow.
    Named(NamedKey),
    /// A key that types text, with that text: `"a"`, `"A"` with Shift, `"+"`.
    Character(String),
    /// A key this list has no name for.
    Other,
}

impl Key {
    /// Whether the user may hold the key to change what another does, so that ⌘ with Enter is one
    /// press and not two. A key without a name may be one too, such as `AltGr`.
    #[must_use]
    pub fn may_be_modifier(&self) -> bool {
        matches!(
            self,
            Self::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Meta)
                | Self::Other
        )
    }
}

/// The keys that shortcuts and edit commands need by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedKey {
    /// Enter or Return.
    Enter,
    /// Escape.
    Escape,
    /// Tab.
    Tab,
    /// Space.
    Space,
    /// Backspace.
    Backspace,
    /// Delete.
    Delete,
    /// The left arrow.
    ArrowLeft,
    /// The right arrow.
    ArrowRight,
    /// The up arrow.
    ArrowUp,
    /// The down arrow.
    ArrowDown,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Either Shift key.
    Shift,
    /// Either Control key.
    Control,
    /// Either Alt or Option key.
    Alt,
    /// Either Windows, Command or Super key.
    Meta,
    /// F1.
    F1,
    /// F2.
    F2,
    /// F3.
    F3,
    /// F4.
    F4,
    /// F5.
    F5,
    /// F6.
    F6,
    /// F7.
    F7,
    /// F8.
    F8,
    /// F9.
    F9,
    /// F10.
    F10,
    /// F11.
    F11,
    /// F12.
    F12,
    /// Menu (opens a context menu).
    ContextMenu,
}

/// Whether a key went down, repeated while held, or came up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    /// The key went down.
    Pressed,
    /// The key is held and the platform repeated it.
    Repeated,
    /// The key came up.
    Released,
}

/// The modifier keys held during an event.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each modifier is held or not, independently of the others"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    /// Shift.
    pub shift: bool,
    /// Control.
    pub control: bool,
    /// Alt, or Option on macOS.
    pub alt: bool,
    /// The Windows, Command or Super key.
    pub meta: bool,
}

impl Modifiers {
    /// No modifier held.
    pub const NONE: Self = Self {
        shift: false,
        control: false,
        alt: false,
        meta: false,
    };
    /// Shift alone.
    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };
    /// Control alone. Control+Shift is `Modifiers { shift: true, ..Modifiers::CONTROL }`.
    pub const CONTROL: Self = Self {
        control: true,
        ..Self::NONE
    };
    /// Alt alone.
    pub const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };
    /// The Windows, Command or Super key alone.
    pub const META: Self = Self {
        meta: true,
        ..Self::NONE
    };
}

/// A touch event for one finger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchEvent {
    /// What the finger did.
    pub phase: TouchPhase,
    /// Which finger, the same from [`TouchPhase::Started`] until it ends. Two fingers at once,
    /// as in a pinch, have different ids.
    pub finger: u64,
    /// Where the finger is.
    pub point: Point,
}

/// What a finger did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    /// It touched the surface.
    Started,
    /// It moved.
    Moved,
    /// It left the surface.
    Ended,
    /// The platform took the touch away, as when a system gesture starts.
    Cancelled,
}

/// An event of the input method for the text field with focus (ADR 0009). The host runs the
/// input method, and the panel that owns the field keeps and draws its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextEvent {
    /// The panel's text field got keyboard focus.
    FocusGained,
    /// The panel's text field lost keyboard focus, which also ends any composing.
    FocusLost,
    /// The text being composed, which the panel draws underlined at the caret in place of the
    /// last preedit. An empty text ends the composing without inserting anything.
    Preedit {
        /// The text so far.
        text: String,
        /// The input method's cursor in `text`, as byte offsets from its start to its end, or
        /// `None` to hide it.
        cursor: Option<(usize, usize)>,
    },
    /// Text to insert at the caret, which ends any composing.
    Commit(String),
}

#[cfg(test)]
mod tests {
    use super::Modifiers;

    #[test]
    fn each_modifier_constant_holds_its_key_alone() {
        let held = |modifiers: Modifiers| {
            [
                modifiers.shift,
                modifiers.control,
                modifiers.alt,
                modifiers.meta,
            ]
        };
        assert_eq!(held(Modifiers::NONE), [false; 4]);
        assert_eq!(held(Modifiers::SHIFT), [true, false, false, false]);
        assert_eq!(held(Modifiers::CONTROL), [false, true, false, false]);
        assert_eq!(held(Modifiers::ALT), [false, false, true, false]);
        assert_eq!(held(Modifiers::META), [false, false, false, true]);
        assert_eq!(Modifiers::NONE, Modifiers::default());
    }

    #[test]
    fn only_a_key_that_changes_others_may_be_a_modifier() {
        use super::{Key, NamedKey};
        for key in [NamedKey::Shift, NamedKey::Control, NamedKey::Alt] {
            assert!(Key::Named(key).may_be_modifier(), "{key:?}");
        }
        assert!(Key::Named(NamedKey::Meta).may_be_modifier());
        assert!(Key::Other.may_be_modifier());
        assert!(!Key::Named(NamedKey::Enter).may_be_modifier());
        assert!(!Key::Character("a".into()).may_be_modifier());
    }
}
