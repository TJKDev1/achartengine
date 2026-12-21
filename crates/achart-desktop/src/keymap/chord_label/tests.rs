use achart_draw::input::{Modifiers, NamedKey};
use achart_host::{Chord, ChordKey};

use super::*;
use crate::keymap::{chord_from_text, chord_text};

fn chord(text: &str) -> Chord {
    chord_from_text(text).unwrap()
}

#[test]
fn labels_follow_each_platforms_convention() {
    // The chord, then its label on macOS, Windows and the rest.
    let cases = [
        ("primary+z", ["⌘Z", "Ctrl+Z", "Ctrl+Z"]),
        ("primary+shift+z", ["⇧⌘Z", "Ctrl+Shift+Z", "Ctrl+Shift+Z"]),
        ("primary+alt+k", ["⌥⌘K", "Ctrl+Alt+K", "Ctrl+Alt+K"]),
        (
            "control+alt+shift+meta+k",
            ["⌃⌥⇧⌘K", "Ctrl+Alt+Shift+Win+K", "Ctrl+Alt+Shift+Super+K"],
        ),
        ("meta+k", ["⌘K", "Win+K", "Super+K"]),
        ("control+k", ["⌃K", "Ctrl+K", "Ctrl+K"]),
        ("control++", ["⌃+", "Ctrl++", "Ctrl++"]),
        ("alt+é", ["⌥É", "Alt+É", "Alt+É"]),
        ("k", ["K", "K", "K"]),
        (
            "shift+page-down",
            ["⇧⇟", "Shift+Page Down", "Shift+Page Down"],
        ),
        ("primary+meta", ["⌘⌘", "Ctrl+Win", "Ctrl+Super"]),
        (
            "control+shift+f12",
            ["⌃⇧F12", "Ctrl+Shift+F12", "Ctrl+Shift+F12"],
        ),
    ];
    let platforms = [Platform::MacOs, Platform::Windows, Platform::Other];
    for (text, labels) in cases {
        for (platform, label) in platforms.into_iter().zip(labels) {
            assert_eq!(
                chord_label(&chord(text), platform),
                label,
                "{text} on {platform:?}"
            );
        }
    }
}

#[test]
fn every_named_key_has_a_label() {
    let cases = [
        (NamedKey::Enter, "↩", "Enter"),
        (NamedKey::Escape, "⎋", "Esc"),
        (NamedKey::Tab, "⇥", "Tab"),
        (NamedKey::Space, "Space", "Space"),
        (NamedKey::Backspace, "⌫", "Backspace"),
        (NamedKey::Delete, "⌦", "Delete"),
        (NamedKey::ArrowLeft, "←", "Left"),
        (NamedKey::ArrowRight, "→", "Right"),
        (NamedKey::ArrowUp, "↑", "Up"),
        (NamedKey::ArrowDown, "↓", "Down"),
        (NamedKey::Home, "↖", "Home"),
        (NamedKey::End, "↘", "End"),
        (NamedKey::PageUp, "⇞", "Page Up"),
        (NamedKey::PageDown, "⇟", "Page Down"),
        (NamedKey::Shift, "⇧", "Shift"),
        (NamedKey::Control, "⌃", "Ctrl"),
        (NamedKey::Alt, "⌥", "Alt"),
        (NamedKey::F1, "F1", "F1"),
        (NamedKey::F2, "F2", "F2"),
        (NamedKey::F3, "F3", "F3"),
        (NamedKey::F4, "F4", "F4"),
        (NamedKey::F5, "F5", "F5"),
        (NamedKey::F6, "F6", "F6"),
        (NamedKey::F7, "F7", "F7"),
        (NamedKey::F8, "F8", "F8"),
        (NamedKey::F9, "F9", "F9"),
        (NamedKey::F10, "F10", "F10"),
        (NamedKey::F11, "F11", "F11"),
        (NamedKey::F12, "F12", "F12"),
        (NamedKey::ContextMenu, "Menu", "Menu"),
    ];
    for (key, mac, other) in cases {
        let chord = Chord {
            modifiers: Modifiers::NONE,
            primary: false,
            key: ChordKey::Named(key),
        };
        assert_eq!(chord_label(&chord, Platform::MacOs), mac, "{key:?}");
        assert_eq!(chord_label(&chord, Platform::Windows), other, "{key:?}");
        assert_eq!(chord_label(&chord, Platform::Other), other, "{key:?}");
    }
}

#[test]
fn a_captured_chord_saves_with_primary_where_it_can() {
    // The key press captured, then what it saves as with Control and with Meta as primary.
    let cases = [
        ("control+z", "primary+z", "control+z"),
        ("meta+z", "meta+z", "primary+z"),
        ("control+shift+z", "primary+shift+z", "control+shift+z"),
        ("alt+meta+z", "alt+meta+z", "primary+alt+z"),
        ("control+meta+z", "control+meta+z", "control+meta+z"),
        ("shift+z", "shift+z", "shift+z"),
        ("z", "z", "z"),
        ("primary+z", "primary+z", "primary+z"),
    ];
    for (captured, control, meta) in cases {
        let saved = |primary: PrimaryModifier| chord_text(&primary.portable(&chord(captured)));
        assert_eq!(saved(PrimaryModifier::Control), control, "{captured}");
        assert_eq!(saved(PrimaryModifier::Meta), meta, "{captured}");
        for primary in [PrimaryModifier::Control, PrimaryModifier::Meta] {
            assert_eq!(
                primary.resolve(&primary.portable(&chord(captured))),
                primary.resolve(&chord(captured)),
                "{captured}: the same keys on {primary:?}"
            );
        }
    }
}

#[test]
fn each_platform_has_its_primary_modifier() {
    assert_eq!(Platform::MacOs.primary(), PrimaryModifier::Meta);
    assert_eq!(Platform::Windows.primary(), PrimaryModifier::Control);
    assert_eq!(Platform::Other.primary(), PrimaryModifier::Control);
    let expected = if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Other
    };
    assert_eq!(Platform::current(), expected);
    assert_eq!(PrimaryModifier::of_this_platform(), expected.primary());
}
