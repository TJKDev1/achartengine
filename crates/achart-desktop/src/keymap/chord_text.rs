//! Chords written as text, such as `control+shift+k`, as the preferences file holds them.

use achart_abi::commands::primary_fits;
use achart_draw::input::{Modifiers, NamedKey};
use achart_host::{Chord, ChordKey};

/// A modifier a chord's text names: the platform's primary modifier, [`Chord::primary`], or
/// one of the four.
#[derive(Clone, Copy)]
enum Held {
    Primary,
    Modifier(Modifiers),
}

/// Each modifier's name, in the order [`chord_text`] writes them.
const MODIFIERS: [(&str, Held); 5] = [
    ("primary", Held::Primary),
    ("control", Held::Modifier(Modifiers::CONTROL)),
    ("alt", Held::Modifier(Modifiers::ALT)),
    ("shift", Held::Modifier(Modifiers::SHIFT)),
    ("meta", Held::Modifier(Modifiers::META)),
];

/// Each named key's name.
const NAMED_KEYS: [(&str, NamedKey); 31] = [
    ("enter", NamedKey::Enter),
    ("escape", NamedKey::Escape),
    ("tab", NamedKey::Tab),
    ("space", NamedKey::Space),
    ("backspace", NamedKey::Backspace),
    ("delete", NamedKey::Delete),
    ("left", NamedKey::ArrowLeft),
    ("right", NamedKey::ArrowRight),
    ("up", NamedKey::ArrowUp),
    ("down", NamedKey::ArrowDown),
    ("home", NamedKey::Home),
    ("end", NamedKey::End),
    ("page-up", NamedKey::PageUp),
    ("page-down", NamedKey::PageDown),
    ("shift", NamedKey::Shift),
    ("control", NamedKey::Control),
    ("alt", NamedKey::Alt),
    ("meta", NamedKey::Meta),
    ("f1", NamedKey::F1),
    ("f2", NamedKey::F2),
    ("f3", NamedKey::F3),
    ("f4", NamedKey::F4),
    ("f5", NamedKey::F5),
    ("f6", NamedKey::F6),
    ("f7", NamedKey::F7),
    ("f8", NamedKey::F8),
    ("f9", NamedKey::F9),
    ("f10", NamedKey::F10),
    ("f11", NamedKey::F11),
    ("f12", NamedKey::F12),
    ("menu", NamedKey::ContextMenu),
];

/// `chord` as text: the modifiers held, in the order `primary`, `control`, `alt`, `shift`,
/// `meta`, each followed by `+`, then the key's name, such as `page-up`, or its character.
/// Control+Shift+K is `control+shift+k`, and Control and the `+` key is `control++`.
///
/// A chord with the platform's primary modifier is written `primary`, as in `primary+z`, not as
/// the modifier it stands for on this platform, so the text means the same on every platform
/// (ADR 0056).
#[must_use]
pub fn chord_text(chord: &Chord) -> String {
    let mut text = String::new();
    for (name, modifier) in MODIFIERS {
        let is_held = match modifier {
            Held::Primary => chord.primary,
            Held::Modifier(modifier) => held(chord.modifiers, modifier),
        };
        if is_held {
            text.push_str(name);
            text.push('+');
        }
    }
    match &chord.key {
        ChordKey::Named(key) => text.push_str(named_key_name(*key)),
        ChordKey::Character(character) => text.push_str(character),
    }
    text
}

/// The chord that `text` writes as [`chord_text`] does, with the modifiers in any order. `None`
/// if a modifier appears twice, `primary` comes with `control` or `meta`, one of which it
/// stands for, or the key is neither a named key nor a character a chord may hold: one
/// character that isn't an upper-case ASCII letter, a space or a control character
/// (ADR 0052).
#[must_use]
pub fn chord_from_text(text: &str) -> Option<Chord> {
    let mut modifiers = Modifiers::NONE;
    let mut primary = false;
    let mut rest = text;
    while let Some((after, modifier)) = MODIFIERS
        .iter()
        .find_map(|&(name, modifier)| Some((modifier_prefix(rest, name)?, modifier)))
    {
        match modifier {
            Held::Primary if primary => return None,
            Held::Primary => primary = true,
            Held::Modifier(modifier) if held(modifiers, modifier) => return None,
            Held::Modifier(modifier) => modifiers = add(modifiers, modifier),
        }
        rest = after;
    }
    if !primary_fits(modifiers, primary) {
        return None;
    }
    let key = match NAMED_KEYS.iter().find(|(name, _)| *name == rest) {
        Some(&(_, key)) => ChordKey::Named(key),
        None if valid_character(rest) => ChordKey::Character(rest.into()),
        None => return None,
    };
    Some(Chord {
        modifiers,
        primary,
        key,
    })
}

/// What follows `name` and a `+` at the start of `rest`, if a key follows them.
fn modifier_prefix<'a>(rest: &'a str, name: &str) -> Option<&'a str> {
    let after = rest.strip_prefix(name)?.strip_prefix('+')?;
    // `shift+` followed by nothing is Shift and the `+` key's text, `shift++`, cut short: the
    // key must still come.
    (!after.is_empty()).then_some(after)
}

/// Whether a chord may hold `text` as its character: the rule of ADR 0052, which
/// `achart-abi` applies to a plugin's keybindings.
fn valid_character(text: &str) -> bool {
    let mut chars = text.chars();
    let (Some(character), None) = (chars.next(), chars.next()) else {
        return false;
    };
    !character.is_ascii_uppercase()
        && !character.is_control()
        && character != ' '
        && character != '\u{a0}'
}

fn named_key_name(key: NamedKey) -> &'static str {
    match key {
        NamedKey::Enter => "enter",
        NamedKey::Escape => "escape",
        NamedKey::Tab => "tab",
        NamedKey::Space => "space",
        NamedKey::Backspace => "backspace",
        NamedKey::Delete => "delete",
        NamedKey::ArrowLeft => "left",
        NamedKey::ArrowRight => "right",
        NamedKey::ArrowUp => "up",
        NamedKey::ArrowDown => "down",
        NamedKey::Home => "home",
        NamedKey::End => "end",
        NamedKey::PageUp => "page-up",
        NamedKey::PageDown => "page-down",
        NamedKey::Shift => "shift",
        NamedKey::Control => "control",
        NamedKey::Alt => "alt",
        NamedKey::Meta => "meta",
        NamedKey::F1 => "f1",
        NamedKey::F2 => "f2",
        NamedKey::F3 => "f3",
        NamedKey::F4 => "f4",
        NamedKey::F5 => "f5",
        NamedKey::F6 => "f6",
        NamedKey::F7 => "f7",
        NamedKey::F8 => "f8",
        NamedKey::F9 => "f9",
        NamedKey::F10 => "f10",
        NamedKey::F11 => "f11",
        NamedKey::F12 => "f12",
        NamedKey::ContextMenu => "menu",
    }
}

/// Whether `modifiers` holds the one modifier in `modifier`.
fn held(modifiers: Modifiers, modifier: Modifiers) -> bool {
    (modifier.shift && modifiers.shift)
        || (modifier.control && modifiers.control)
        || (modifier.alt && modifiers.alt)
        || (modifier.meta && modifiers.meta)
}

fn add(modifiers: Modifiers, modifier: Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift || modifier.shift,
        control: modifiers.control || modifier.control,
        alt: modifiers.alt || modifier.alt,
        meta: modifiers.meta || modifier.meta,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(modifiers: Modifiers, key: ChordKey) -> Chord {
        Chord {
            modifiers,
            primary: false,
            key,
        }
    }

    fn primary(modifiers: Modifiers, key: ChordKey) -> Chord {
        Chord {
            primary: true,
            ..chord(modifiers, key)
        }
    }

    fn character(text: &str) -> ChordKey {
        ChordKey::Character(text.into())
    }

    #[test]
    fn chords_round_trip_through_text() {
        let control_shift = Modifiers {
            shift: true,
            ..Modifiers::CONTROL
        };
        let all = Modifiers {
            shift: true,
            control: true,
            alt: true,
            meta: true,
        };
        let cases = [
            (chord(Modifiers::NONE, character("k")), "k"),
            (chord(control_shift, character("k")), "control+shift+k"),
            (chord(Modifiers::CONTROL, character("+")), "control++"),
            (chord(Modifiers::NONE, character("+")), "+"),
            (chord(Modifiers::ALT, character("é")), "alt+é"),
            (
                chord(all, ChordKey::Named(NamedKey::PageDown)),
                "control+alt+shift+meta+page-down",
            ),
            (
                chord(Modifiers::CONTROL, ChordKey::Named(NamedKey::Shift)),
                "control+shift",
            ),
            (
                chord(Modifiers::SHIFT, ChordKey::Named(NamedKey::Meta)),
                "shift+meta",
            ),
            (primary(Modifiers::NONE, character("z")), "primary+z"),
            (primary(Modifiers::NONE, character("+")), "primary++"),
            (primary(Modifiers::SHIFT, character("z")), "primary+shift+z"),
            (
                primary(
                    Modifiers {
                        shift: true,
                        ..Modifiers::ALT
                    },
                    ChordKey::Named(NamedKey::Tab),
                ),
                "primary+alt+shift+tab",
            ),
            (
                primary(Modifiers::NONE, ChordKey::Named(NamedKey::Control)),
                "primary+control",
            ),
            (
                chord(control_shift, ChordKey::Named(NamedKey::F12)),
                "control+shift+f12",
            ),
        ];
        for (chord, text) in cases {
            assert_eq!(chord_text(&chord), text, "{chord:?}");
            assert_eq!(chord_from_text(text), Some(chord), "{text}");
        }
    }

    #[test]
    fn every_named_key_round_trips() {
        for (name, key) in NAMED_KEYS {
            assert_eq!(named_key_name(key), name);
            let chord = chord(Modifiers::META, ChordKey::Named(key));
            assert_eq!(chord_from_text(&chord_text(&chord)), Some(chord), "{name}");
        }
    }

    #[test]
    fn modifiers_may_come_in_any_order() {
        let control_shift = Modifiers {
            shift: true,
            ..Modifiers::CONTROL
        };
        assert_eq!(
            chord_from_text("shift+control+k"),
            Some(chord(control_shift, character("k")))
        );
        let alt_shift = Modifiers {
            shift: true,
            ..Modifiers::ALT
        };
        for text in ["shift+primary+alt+k", "alt+shift+primary+k"] {
            assert_eq!(
                chord_from_text(text),
                Some(primary(alt_shift, character("k"))),
                "{text}"
            );
        }
    }

    #[test]
    fn malformed_text_is_refused() {
        for text in [
            "",
            "K",
            "control+K",
            "kk",
            "control+control+k",
            "shift+alt+shift+k",
            "control+",
            "control+ ",
            "\u{a0}",
            "\t",
            "page up",
            "hyper+k",
            "primary+",
            "primary+primary+k",
            "primary+shift+primary+k",
            "primary+control+k",
            "meta+primary+k",
            "Primary+k",
            "primary",
        ] {
            assert_eq!(chord_from_text(text), None, "{text:?}");
        }
    }
}
