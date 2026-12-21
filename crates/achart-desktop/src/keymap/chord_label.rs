//! Chords as a settings screen or a menu shows them, such as `⇧⌘Z` on macOS and
//! `Ctrl+Shift+Z` elsewhere, and the chord a captured key press saves as (#474).

use achart_draw::input::NamedKey;
use achart_host::{Chord, ChordKey};

use super::PrimaryModifier;

/// The platform whose conventions a chord's label follows, and whose primary modifier
/// `primary` stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// macOS: modifiers as symbols with no `+`, in the order `⌃⌥⇧⌘`.
    MacOs,
    /// Windows: names joined by `+`, with Meta as `Win`.
    Windows,
    /// Linux and every other platform: as on Windows, with Meta as `Super`.
    Other,
}

impl Platform {
    /// The platform this runs on.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Other
        }
    }

    /// The modifier `primary` stands for here: Meta on macOS, Control elsewhere.
    #[must_use]
    pub const fn primary(self) -> PrimaryModifier {
        match self {
            Self::MacOs => PrimaryModifier::Meta,
            Self::Windows | Self::Other => PrimaryModifier::Control,
        }
    }
}

/// `chord` as `platform` shows it, with `primary` resolved to the platform's modifier: `primary+
/// shift+z` is `⇧⌘Z` on macOS and `Ctrl+Shift+Z` elsewhere. A letter shows in upper case, as
/// on the keys.
#[must_use]
pub fn chord_label(chord: &Chord, platform: Platform) -> String {
    let chord = platform.primary().resolve(chord);
    let held = chord.modifiers;
    let mut label = String::new();
    let modifiers = [
        (held.control, NamedKey::Control),
        (held.alt, NamedKey::Alt),
        (held.shift, NamedKey::Shift),
        (held.meta, NamedKey::Meta),
    ];
    for (_, modifier) in modifiers.into_iter().filter(|&(is_held, _)| is_held) {
        label.push_str(named_key_label(modifier, platform));
        if platform != Platform::MacOs {
            label.push('+');
        }
    }
    match &chord.key {
        ChordKey::Named(key) => label.push_str(named_key_label(*key, platform)),
        ChordKey::Character(character) => {
            label.extend(character.chars().flat_map(char::to_uppercase));
        }
    }
    label
}

/// `key`'s label on `platform`.
fn named_key_label(key: NamedKey, platform: Platform) -> &'static str {
    let (mac, windows, other) = match key {
        NamedKey::Enter => ("↩", "Enter", "Enter"),
        NamedKey::Escape => ("⎋", "Esc", "Esc"),
        NamedKey::Tab => ("⇥", "Tab", "Tab"),
        NamedKey::Space => ("Space", "Space", "Space"),
        NamedKey::Backspace => ("⌫", "Backspace", "Backspace"),
        NamedKey::Delete => ("⌦", "Delete", "Delete"),
        NamedKey::ArrowLeft => ("←", "Left", "Left"),
        NamedKey::ArrowRight => ("→", "Right", "Right"),
        NamedKey::ArrowUp => ("↑", "Up", "Up"),
        NamedKey::ArrowDown => ("↓", "Down", "Down"),
        NamedKey::Home => ("↖", "Home", "Home"),
        NamedKey::End => ("↘", "End", "End"),
        NamedKey::PageUp => ("⇞", "Page Up", "Page Up"),
        NamedKey::PageDown => ("⇟", "Page Down", "Page Down"),
        NamedKey::Shift => ("⇧", "Shift", "Shift"),
        NamedKey::Control => ("⌃", "Ctrl", "Ctrl"),
        NamedKey::Alt => ("⌥", "Alt", "Alt"),
        NamedKey::Meta => ("⌘", "Win", "Super"),
        NamedKey::F1 => ("F1", "F1", "F1"),
        NamedKey::F2 => ("F2", "F2", "F2"),
        NamedKey::F3 => ("F3", "F3", "F3"),
        NamedKey::F4 => ("F4", "F4", "F4"),
        NamedKey::F5 => ("F5", "F5", "F5"),
        NamedKey::F6 => ("F6", "F6", "F6"),
        NamedKey::F7 => ("F7", "F7", "F7"),
        NamedKey::F8 => ("F8", "F8", "F8"),
        NamedKey::F9 => ("F9", "F9", "F9"),
        NamedKey::F10 => ("F10", "F10", "F10"),
        NamedKey::F11 => ("F11", "F11", "F11"),
        NamedKey::F12 => ("F12", "F12", "F12"),
        NamedKey::ContextMenu => ("Menu", "Menu", "Menu"),
    };
    match platform {
        Platform::MacOs => mac,
        Platform::Windows => windows,
        Platform::Other => other,
    }
}

impl PrimaryModifier {
    /// The chord to save for `captured`, a key press the user made to bind a command: with
    /// `primary` in place of this modifier when it holds this modifier and not the other of
    /// Control and Meta, so a binding made on one platform works on every other. Ctrl+Z
    /// captured with [`Control`](Self::Control) saves as `primary+z`, and Ctrl+Meta+Z as it
    /// is, since `primary` can't come with Control or Meta.
    #[must_use]
    pub fn portable(self, captured: &Chord) -> Chord {
        let mut modifiers = captured.modifiers;
        let (this, other) = match self {
            Self::Control => (&mut modifiers.control, captured.modifiers.meta),
            Self::Meta => (&mut modifiers.meta, captured.modifiers.control),
        };
        if captured.primary || !*this || other {
            return captured.clone();
        }
        *this = false;
        Chord {
            modifiers,
            primary: true,
            key: captured.key.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
