//! Editing one line of text: the caret, the selection and the edit keys (ADR 0009).
//!
//! The caret moves between the places the measurer says a caret may stand, which are grapheme
//! boundaries, and by word between runs of whitespace. Moving by word as a word-segmentation
//! library would needs a new dependency (ADR 0063), so a word here is what lies between spaces.

use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::input::{Key, KeyEvent, Modifiers, NamedKey};
use achart_draw::text::Metrics;

use crate::history::EditKind;

/// The caret and the other end of the selection, as byte offsets into the text. They are equal
/// when nothing is selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Caret {
    pub(crate) caret: usize,
    pub(crate) anchor: usize,
}

/// A text replacement made by an edit key, with the edit kind for undo coalescing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextEdit {
    pub(crate) text: String,
    pub(crate) kind: EditKind,
}

/// What an edit key did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Edited {
    /// The text after the edit and what kind of edit made it, if the text changed.
    pub(crate) change: Option<TextEdit>,
    /// Text the key copied or cut, for the clipboard.
    pub(crate) copied: Option<String>,
    /// Whether the key was an edit key.
    pub(crate) used: bool,
}

impl Caret {
    /// A caret at `offset` with nothing selected.
    pub(crate) const fn at(offset: usize) -> Self {
        Self {
            caret: offset,
            anchor: offset,
        }
    }

    /// The selection's start and end, in order.
    pub(crate) fn selection(self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    /// Whether some text is selected.
    pub(crate) fn has_selection(self) -> bool {
        self.caret != self.anchor
    }

    /// The caret moved into `text`, which may have changed under it: each end is kept to the
    /// text's length and moved back to a character's start.
    pub(crate) fn within(self, text: &str) -> Self {
        Self {
            caret: floor_char(text, self.caret),
            anchor: floor_char(text, self.anchor),
        }
    }

    /// The caret moved to `offset`, keeping the anchor when `extend` is set.
    fn moved(self, offset: usize, extend: bool) -> Self {
        Self {
            caret: offset,
            anchor: if extend { self.anchor } else { offset },
        }
    }
}

/// The places a caret may stand in `text`, in order: the boundaries `metrics` gives that fall
/// on a character's start, or each character's start if it gives none, and always 0 and the
/// text's length.
pub(crate) fn stops(text: &str, metrics: &Metrics) -> Vec<usize> {
    let mut stops: Vec<usize> = if metrics.boundaries.is_empty() {
        text.char_indices().map(|(offset, _)| offset).collect()
    } else {
        metrics
            .boundaries
            .iter()
            .map(|boundary| boundary.offset)
            .filter(|&offset| text.is_char_boundary(offset))
            .collect()
    };
    stops.push(0);
    stops.push(text.len());
    stops.sort_unstable();
    stops.dedup();
    stops
}

/// `text` with the selection replaced by `insert`, and the caret after what was inserted.
pub(crate) fn replace(text: &str, caret: Caret, insert: &str) -> (String, Caret) {
    let (start, end) = caret.selection();
    let before = text.get(..start).unwrap_or(text);
    let after = text.get(end..).unwrap_or_default();
    let mut edited = String::with_capacity(before.len() + insert.len() + after.len());
    edited.push_str(before);
    let mut chars = insert.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                chars.next_if_eq(&'\n');
                edited.push(' ');
            }
            '\n' | '\t' | '\u{85}' | '\u{2028}' | '\u{2029}' => edited.push(' '),
            ch if ch.is_control() => {}
            ch => edited.push(ch),
        }
    }
    let caret = Caret::at(edited.len());
    edited.push_str(after);
    (edited, caret)
}

/// Applies an edit key to `text`. Commands go with Control or the Command key, and moving or
/// deleting by word with Control or Alt (Option on macOS).
pub(crate) fn key(text: &str, stops: &[usize], caret: &mut Caret, event: &KeyEvent) -> Edited {
    let modifiers = event.modifiers;
    let command = modifiers.control || modifiers.meta;
    match &event.key {
        Key::Named(named) => named_key(text, stops, caret, *named, modifiers),
        Key::Character(_) if command && !types_text(event) => {
            command_key(text, caret, &event.unmodified)
        }
        Key::Character(_) | Key::Other => Edited::default(),
    }
}

/// Whether a character key types text rather than giving a command; its text then arrives as
/// the input method's commit.
///
/// A key with Command never types. `AltGr`, which types `@` on a German layout and `ą` on a Polish
/// one, arrives as Control and Alt together (ADR 0056), so those two without Command type. Alt
/// alone types when it gave another character than the key's own, as Option+O gives `ø` on
/// macOS; Alt with the key's own letter is a menu mnemonic or a chord, and so is Control with
/// it, Shift aside.
pub(crate) fn types_text(event: &KeyEvent) -> bool {
    let Key::Character(text) = &event.key else {
        return false;
    };
    let modifiers = event.modifiers;
    if modifiers.meta {
        return false;
    }
    if modifiers.control && modifiers.alt {
        return true;
    }
    if modifiers.control || modifiers.alt {
        return another_character(text, &event.unmodified);
    }
    true
}

/// Whether `text` is another character than the key's own, `unmodified`, Shift's case aside.
fn another_character(text: &str, unmodified: &Key) -> bool {
    let Key::Character(own) = unmodified else {
        return true;
    };
    !text.chars().map(lower_case).eq(own.chars().map(lower_case))
}

/// `letter` in lower case, for the letters keyboard layouts put on their keys: ASCII, Latin-1,
/// Latin Extended-A, Greek, basic Cyrillic and Ukrainian `Ґ`. Other characters are returned as
/// they are.
///
/// In those blocks each capital is a fixed distance below its small letter, or, in Latin
/// Extended-A, right before it. Unicode's full case tables, through `str::to_lowercase`, would
/// add about 9 KB to every plugin's gzipped `.wasm` (#732).
fn lower_case(letter: char) -> char {
    let even = u32::from(letter).is_multiple_of(2);
    let distance = match letter {
        'A'..='Z' | 'À'..='Ö' | 'Ø'..='Þ' | 'Α'..='Ρ' | 'Σ'..='Ω' | 'А'..='Я' => 0x20,
        'Ѐ'..='Џ' => 0x50,
        // Pairs whose capital has an even code point; İ and ı, between them, have no pair.
        'Ā'..='į' | 'Ĳ'..='ķ' | 'Ŋ'..='ŷ' | 'Ґ' if even => 1,
        // Pairs whose capital has an odd one.
        'Ĺ'..='ň' | 'Ź'..='ž' if !even => 1,
        // The final sigma reads as the sigma Σ gives.
        'ς' => 1,
        _ => return letter,
    };
    char::from_u32(u32::from(letter) + distance).unwrap_or(letter)
}

fn named_key(
    text: &str,
    stops: &[usize],
    caret: &mut Caret,
    named: NamedKey,
    modifiers: Modifiers,
) -> Edited {
    let by_word = modifiers.control || modifiers.alt;
    let shift = modifiers.shift;
    let step = |forward: bool| step(text, stops, caret.caret, forward, by_word);
    let moved = |caret: &mut Caret, offset: usize| {
        *caret = caret.moved(offset, shift);
        Edited {
            used: true,
            ..Edited::default()
        }
    };
    match named {
        // Command with an arrow goes to the line's start or end, as on macOS; the text is one
        // line.
        NamedKey::ArrowLeft if modifiers.meta => moved(caret, 0),
        NamedKey::ArrowRight if modifiers.meta => moved(caret, text.len()),
        NamedKey::ArrowLeft | NamedKey::ArrowRight => {
            let forward = named == NamedKey::ArrowRight;
            if caret.has_selection() && !shift {
                let (start, end) = caret.selection();
                return moved(caret, if forward { end } else { start });
            }
            moved(caret, step(forward))
        }
        NamedKey::Home => moved(caret, 0),
        NamedKey::End => moved(caret, text.len()),
        NamedKey::Backspace | NamedKey::Delete => {
            delete_key(text, stops, caret, named == NamedKey::Delete, by_word)
        }
        NamedKey::Enter
        | NamedKey::Escape
        | NamedKey::Tab
        | NamedKey::Space
        | NamedKey::ArrowUp
        | NamedKey::ArrowDown
        | NamedKey::PageUp
        | NamedKey::PageDown
        | NamedKey::Shift
        | NamedKey::Control
        | NamedKey::Alt
        | NamedKey::Meta
        | NamedKey::F1
        | NamedKey::F2
        | NamedKey::F3
        | NamedKey::F4
        | NamedKey::F5
        | NamedKey::F6
        | NamedKey::F7
        | NamedKey::F8
        | NamedKey::F9
        | NamedKey::F10
        | NamedKey::F11
        | NamedKey::F12
        | NamedKey::ContextMenu => Edited::default(),
    }
}

fn delete_key(
    text: &str,
    stops: &[usize],
    caret: &mut Caret,
    forward: bool,
    by_word: bool,
) -> Edited {
    let had_selection = caret.has_selection();
    if !had_selection {
        let next = step(text, stops, caret.caret, forward, by_word);
        *caret = caret.moved(next, true);
    }
    let kind = if had_selection {
        EditKind::Replace
    } else if forward {
        EditKind::Delete
    } else {
        EditKind::Backspace
    };
    delete_selection(text, caret, kind)
}

/// Select all, copy and cut, by the key's letter on a layout without modifiers.
fn command_key(text: &str, caret: &mut Caret, unmodified: &Key) -> Edited {
    let Key::Character(letter) = unmodified else {
        return Edited::default();
    };
    let selected = || {
        let (start, end) = caret.selection();
        text.get(start..end).map(String::from)
    };
    match letter.to_ascii_lowercase().as_str() {
        "a" => {
            *caret = Caret {
                caret: text.len(),
                anchor: 0,
            };
            Edited {
                used: true,
                ..Edited::default()
            }
        }
        "c" if caret.has_selection() => Edited {
            copied: selected(),
            used: true,
            ..Edited::default()
        },
        "x" if caret.has_selection() => Edited {
            copied: selected(),
            ..delete_selection(text, caret, EditKind::Replace)
        },
        _ => Edited::default(),
    }
}

fn delete_selection(text: &str, caret: &mut Caret, kind: EditKind) -> Edited {
    if !caret.has_selection() {
        return Edited {
            used: true,
            ..Edited::default()
        };
    }
    let (edited, after) = replace(text, *caret, "");
    *caret = after;
    Edited {
        change: Some(TextEdit { text: edited, kind }),
        copied: None,
        used: true,
    }
}

/// The stop one grapheme or one word from `from`, forward or back.
fn step(text: &str, stops: &[usize], from: usize, forward: bool, by_word: bool) -> usize {
    match (forward, by_word) {
        (true, false) => stops
            .iter()
            .copied()
            .find(|&stop| stop > from)
            .unwrap_or(text.len()),
        (false, false) => stops
            .iter()
            .copied()
            .rev()
            .find(|&stop| stop < from)
            .unwrap_or(0),
        (true, true) => {
            let end = word_end(text, from);
            stops
                .iter()
                .copied()
                .find(|&stop| stop >= end)
                .unwrap_or(text.len())
        }
        (false, true) => {
            let start = word_start(text, from);
            stops
                .iter()
                .copied()
                .rev()
                .find(|&stop| stop <= start)
                .unwrap_or(0)
        }
    }
}

/// Where the next word starts after `from`: past the rest of the word at `from`, then past the
/// whitespace after it.
fn word_end(text: &str, from: usize) -> usize {
    let rest = text.get(from..).unwrap_or_default();
    let mut chars = rest.char_indices().skip_while(|(_, c)| !c.is_whitespace());
    let next = chars.find(|(_, c)| !c.is_whitespace());
    next.map_or(text.len(), |(offset, _)| from + offset)
}

/// Where the word before `from` starts: back past whitespace, then past the word.
fn word_start(text: &str, from: usize) -> usize {
    let before = text.get(..from).unwrap_or_default();
    let mut chars = before
        .char_indices()
        .rev()
        .skip_while(|(_, c)| c.is_whitespace());
    let mut start = None;
    for (offset, c) in chars.by_ref() {
        if c.is_whitespace() {
            break;
        }
        start = Some(offset);
    }
    start.unwrap_or(0)
}

/// `offset` kept to `text`'s length and moved back to the start of the character it falls in.
fn floor_char(text: &str, offset: usize) -> usize {
    (0..=offset.min(text.len()))
        .rev()
        .find(|&offset| text.is_char_boundary(offset))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
