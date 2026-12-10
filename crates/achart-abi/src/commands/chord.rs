//! The keys of a keybinding, and their numbers in the section.

use alloc::string::String;

use achart_draw::input::{Modifiers, NamedKey};

use crate::DecodeError;
use crate::read::Reader;

/// The keys a keybinding presses: a key, with the modifiers held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chord {
    /// The modifiers held, exactly: Control+K doesn't match Control+Shift+K.
    pub modifiers: Modifiers,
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

const EXPECTED_MODIFIERS: &str = "a chord's modifiers: an integer from 0 to 15";
const EXPECTED_KEY: &str = "a key: [0, named key] or [1, a character, not A to Z or blank]";

impl Chord {
    /// Reads a chord, `[modifiers, key]`.
    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.fields(2, "a chord: an array of 2")?;
        let at = reader.at();
        let modifiers = modifiers_from_bits(reader.uint(EXPECTED_MODIFIERS)?).ok_or(
            DecodeError::Malformed {
                expected: EXPECTED_MODIFIERS,
                at,
            },
        )?;
        let key = read_key(reader)?;
        Ok(Self { modifiers, key })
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
const NAMED_KEYS: [NamedKey; 18] = [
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
        assert_eq!(named_key_from_tag(18), None);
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
