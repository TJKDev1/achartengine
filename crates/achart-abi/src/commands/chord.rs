//! The keys of a keybinding, and their numbers in the section.

use alloc::string::String;

use achart_draw::input::{Modifiers, NamedKey};

use crate::DecodeError;
use crate::read::Reader;
use crate::write::Writer;

/// The keys a keybinding presses: a key, with the modifiers held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    /// The modifiers held, exactly: Control+K doesn't match Control+Shift+K.
    pub modifiers: Modifiers,
    /// Whether the platform's primary modifier is held too: Command, the Meta key, on macOS,
    /// and Control elsewhere, so `primary+z` can be undo on every platform. A chord with it
    /// holds neither Control nor Meta in `modifiers`, so it stands for one set of modifiers on
    /// each platform ([`primary_fits`]).
    pub primary: bool,
    /// The key pressed.
    pub key: ChordKey,
}

/// The key of a [`Chord`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChordKey {
    /// A key with a name, such as Escape or an arrow.
    Named(NamedKey),
    /// A key that types a character, as the keyboard layout types it without Shift: `k`,
    /// never `K`, and never a space or a control character, which [`NamedKey`] covers.
    Character(String),
}

const EXPECTED_MODIFIERS: &str = "a chord's modifiers: an integer from 0 to 31, with 16 (primary) \
                                  only without 2 (Control) and 8 (Meta)";
const EXPECTED_KEY: &str = "a key: [0, named key] or [1, a character, not A to Z or blank]";

impl Chord {
    /// Reads a chord, `[modifiers, key]`.
    pub(crate) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.fields(2, "a chord: an array of 2")?;
        let at = reader.at();
        let (modifiers, primary) = chord_modifiers_from_bits(reader.uint(EXPECTED_MODIFIERS)?)
            .ok_or(DecodeError::Malformed {
                expected: EXPECTED_MODIFIERS,
                at,
            })?;
        let key = read_key(reader)?;
        Ok(Self {
            modifiers,
            primary,
            key,
        })
    }
}

impl Chord {
    /// Writes the chord as [`Chord::read`] reads it, as the shell's Installed message carries
    /// each command's chords (ADR 0064).
    pub(crate) fn write(&self, writer: &mut Writer) {
        writer.array(2);
        writer.uint(chord_bits(self.modifiers, self.primary));
        writer.array(2);
        match &self.key {
            ChordKey::Named(key) => {
                writer.uint(0);
                writer.uint(named_key_tag(*key));
            }
            ChordKey::Character(character) => {
                writer.uint(1);
                writer.str(character);
            }
        }
    }
}

fn read_key(reader: &mut Reader<'_>) -> Result<ChordKey, DecodeError> {
    let at = reader.at();
    let malformed = DecodeError::Malformed {
        expected: EXPECTED_KEY,
        at,
    };
    reader.fields(2, EXPECTED_KEY)?;
    match reader.uint(EXPECTED_KEY)? {
        0 => named_key_from_tag(reader.uint(EXPECTED_KEY)?)
            .map(ChordKey::Named)
            .ok_or(malformed),
        1 => {
            let character = reader.str(EXPECTED_KEY)?;
            if valid_character(character) {
                Ok(ChordKey::Character(character.into()))
            } else {
                Err(malformed)
            }
        }
        _ => Err(malformed),
    }
}

/// The modifiers as a sum of `1` Shift, `2` Control, `4` Alt and `8` Meta.
pub(super) const fn modifier_bits(modifiers: Modifiers) -> u64 {
    let Modifiers {
        shift,
        control,
        alt,
        meta,
    } = modifiers;
    shift as u64 + 2 * control as u64 + 4 * alt as u64 + 8 * meta as u64
}

/// A chord's modifiers as a sum: [`modifier_bits`], and `16` for the primary modifier.
pub(super) const fn chord_bits(modifiers: Modifiers, primary: bool) -> u64 {
    modifier_bits(modifiers) + 16 * primary as u64
}

/// Whether a chord may hold `modifiers` with `primary`: the primary modifier is Control or
/// Meta, depending on the platform, so a chord with it holds neither of them.
#[must_use]
pub const fn primary_fits(modifiers: Modifiers, primary: bool) -> bool {
    !primary || (!modifiers.control && !modifiers.meta)
}

/// The modifiers and the primary modifier whose bits `bits` are, as [`chord_bits`] writes
/// them, or `None` past the five or for a sum [`primary_fits`] refuses.
fn chord_modifiers_from_bits(bits: u64) -> Option<(Modifiers, bool)> {
    let primary = bits & 0b1_0000 != 0;
    let modifiers = modifiers_from_bits(bits & !0b1_0000)?;
    primary_fits(modifiers, primary).then_some((modifiers, primary))
}

/// The modifiers whose bits `bits` are, or `None` past the four.
fn modifiers_from_bits(bits: u64) -> Option<Modifiers> {
    (bits <= 0b1111).then_some(Modifiers {
        shift: bits & 1 != 0,
        control: bits & 0b10 != 0,
        alt: bits & 0b100 != 0,
        meta: bits & 0b1000 != 0,
    })
}

/// Every named key, in the order of their numbers.
const NAMED_KEYS: [NamedKey; 31] = [
    NamedKey::Enter,
    NamedKey::Escape,
    NamedKey::Tab,
    NamedKey::Space,
    NamedKey::Backspace,
    NamedKey::Delete,
    NamedKey::ArrowLeft,
    NamedKey::ArrowRight,
    NamedKey::ArrowUp,
    NamedKey::ArrowDown,
    NamedKey::Home,
    NamedKey::End,
    NamedKey::PageUp,
    NamedKey::PageDown,
    NamedKey::Shift,
    NamedKey::Control,
    NamedKey::Alt,
    NamedKey::Meta,
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
    NamedKey::ContextMenu,
];

/// The key's number in the section: its place in [`NAMED_KEYS`], which a test checks.
pub(super) const fn named_key_tag(key: NamedKey) -> u64 {
    match key {
        NamedKey::Enter => 0,
        NamedKey::Escape => 1,
        NamedKey::Tab => 2,
        NamedKey::Space => 3,
        NamedKey::Backspace => 4,
        NamedKey::Delete => 5,
        NamedKey::ArrowLeft => 6,
        NamedKey::ArrowRight => 7,
        NamedKey::ArrowUp => 8,
        NamedKey::ArrowDown => 9,
        NamedKey::Home => 10,
        NamedKey::End => 11,
        NamedKey::PageUp => 12,
        NamedKey::PageDown => 13,
        NamedKey::Shift => 14,
        NamedKey::Control => 15,
        NamedKey::Alt => 16,
        NamedKey::Meta => 17,
        NamedKey::F1 => 18,
        NamedKey::F2 => 19,
        NamedKey::F3 => 20,
        NamedKey::F4 => 21,
        NamedKey::F5 => 22,
        NamedKey::F6 => 23,
        NamedKey::F7 => 24,
        NamedKey::F8 => 25,
        NamedKey::F9 => 26,
        NamedKey::F10 => 27,
        NamedKey::F11 => 28,
        NamedKey::F12 => 29,
        NamedKey::ContextMenu => 30,
    }
}

fn named_key_from_tag(tag: u64) -> Option<NamedKey> {
    NAMED_KEYS
        .into_iter()
        .find(|&key| named_key_tag(key) == tag)
}

/// Whether `character` is one character a chord can name. Upper-case ASCII letters are out,
/// since a chord writes them as the lower-case letter with Shift. So are spaces and control
/// characters, which are named keys, such as Space and Enter, or type nothing.
pub(super) const fn valid_character(character: &str) -> bool {
    let (first, second) = match character.as_bytes() {
        [first] => (*first, None),
        [first, second, ..] => (*first, Some(*second)),
        [] => return false,
    };
    // A `const fn` has no `chars`, so this reads the bytes. The length of a UTF-8 character
    // from its first byte. `character` is a str, so the
    // bytes after the first are a valid continuation.
    let len = match first {
        0x00..=0x7f => 1,
        0x80..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xff => 4,
    };
    // U+0000 to U+0020 and U+007F in one byte, and U+0080 to U+00A0 as 0xc2 then 0x80 to 0xa0:
    // the controls, the space and the no-break space.
    let space_or_control = matches!(first, 0x00..=0x20 | 0x7f)
        || (first == 0xc2 && matches!(second, Some(0x80..=0xa0)));
    character.len() == len && !first.is_ascii_uppercase() && !space_or_control
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_key_tags_follow_the_list() {
        for (tag, key) in (0..).zip(NAMED_KEYS) {
            assert_eq!(named_key_tag(key), tag, "{key:?}");
            assert_eq!(named_key_from_tag(tag), Some(key), "{key:?}");
        }
        assert_eq!(named_key_from_tag(31), None);
    }

    #[test]
    fn modifier_bits_round_trip() {
        for bits in 0..16 {
            let modifiers = modifiers_from_bits(bits).unwrap();
            assert_eq!(modifier_bits(modifiers), bits, "{modifiers:?}");
        }
        assert_eq!(modifiers_from_bits(16), None);
        for (modifiers, bits) in [
            (Modifiers::NONE, 0),
            (Modifiers::SHIFT, 1),
            (Modifiers::CONTROL, 2),
            (Modifiers::ALT, 4),
            (Modifiers::META, 8),
        ] {
            assert_eq!(modifier_bits(modifiers), bits, "{modifiers:?}");
        }
    }

    #[test]
    fn the_primary_modifier_is_sixteen_without_control_or_meta() {
        for bits in 0..32 {
            let expected = (bits & 16 == 0 || bits & 0b1010 == 0).then(|| {
                let modifiers = modifiers_from_bits(bits & 15).unwrap();
                (modifiers, bits & 16 != 0)
            });
            assert_eq!(chord_modifiers_from_bits(bits), expected, "{bits}");
            if let Some((modifiers, primary)) = expected {
                assert_eq!(chord_bits(modifiers, primary), bits, "{bits}");
            }
        }
        assert_eq!(chord_modifiers_from_bits(32), None);
        assert_eq!(chord_modifiers_from_bits(48), None);
        assert_eq!(chord_bits(Modifiers::SHIFT, true), 17);
        assert!(primary_fits(Modifiers::CONTROL, false));
        assert!(primary_fits(Modifiers::META, false));
        assert!(primary_fits(Modifiers::SHIFT, true));
        assert!(primary_fits(Modifiers::ALT, true));
        assert!(!primary_fits(Modifiers::CONTROL, true));
        assert!(!primary_fits(Modifiers::META, true));
    }

    #[test]
    fn a_character_is_one_lower_case_character() {
        for (character, valid) in [
            ("k", true),
            ("+", true),
            ("é", true),
            ("€", true),
            ("😀", true),
            ("", false),
            ("K", false),
            ("kk", false),
            ("é1", false),
            (" ", false),
            ("\n", false),
            ("\t", false),
            ("\u{7f}", false),
            ("\u{85}", false),
            ("\u{a0}", false),
            ("\u{a1}", true),
            ("!", true),
            ("~", true),
        ] {
            assert_eq!(valid_character(character), valid, "{character:?}");
        }
    }
}
