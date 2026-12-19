use alloc::vec::Vec;

use achart_draw::input::{Key, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_draw::text::{Boundary, Metrics};

use super::{Caret, Edited, key, lower_case, replace, stops};
use crate::history::EditKind;

/// The boundaries a measurer would give for `text`, one per character, with `e` and a combining
/// acute accent (U+0301) as one grapheme.
fn boundaries(text: &str) -> Metrics {
    let mut boundaries = Vec::new();
    let mut x = 0.0;
    for (offset, c) in text.char_indices() {
        if c != '\u{301}' {
            boundaries.push(Boundary { offset, x });
            x += 6.0;
        }
    }
    boundaries.push(Boundary {
        offset: text.len(),
        x,
    });
    Metrics {
        boundaries,
        ..Metrics::default()
    }
}

fn press(named: NamedKey, modifiers: Modifiers) -> KeyEvent {
    KeyEvent {
        key: Key::Named(named),
        unmodified: Key::Named(named),
        state: KeyState::Pressed,
        modifiers,
    }
}

fn command(letter: &str) -> KeyEvent {
    KeyEvent {
        key: Key::Character(letter.into()),
        unmodified: Key::Character(letter.into()),
        state: KeyState::Pressed,
        modifiers: Modifiers::CONTROL,
    }
}

/// Applies `event` to `text` with the caret at `caret`, and returns the caret after it and
/// what the key did.
fn apply(text: &str, caret: Caret, event: &KeyEvent) -> (Caret, Edited) {
    let stops = stops(text, &boundaries(text));
    let mut caret = caret;
    let edited = key(text, &stops, &mut caret, event);
    (caret, edited)
}

fn moved(text: &str, at: usize, named: NamedKey, modifiers: Modifiers) -> usize {
    apply(text, Caret::at(at), &press(named, modifiers)).0.caret
}

const WORD: Modifiers = Modifiers::CONTROL;
const NONE: Modifiers = Modifiers::NONE;
const BACK: NamedKey = NamedKey::Backspace;
const DELETE: NamedKey = NamedKey::Delete;

/// A selection from `anchor` to `caret`.
const fn selected(caret: usize, anchor: usize) -> Caret {
    Caret { caret, anchor }
}

/// The caret, the key and its modifiers, the text after, the caret after, and the case's name.
type DeleteCase = (
    Caret,
    NamedKey,
    Modifiers,
    Option<&'static str>,
    usize,
    &'static str,
);

#[test]
fn stops_are_the_measured_boundaries_on_characters_with_both_ends() {
    let text = "e\u{301}x";
    assert_eq!(
        stops(text, &boundaries(text)),
        [0, 3, 4],
        "the accent joins the e"
    );
    let odd = Metrics {
        boundaries: alloc::vec![
            Boundary { offset: 2, x: 0.0 },
            Boundary { offset: 1, x: 0.0 }
        ],
        ..Metrics::default()
    };
    // Offset 2 falls inside the accent, which starts at 1.
    assert_eq!(
        stops(text, &odd),
        [0, 1, 4],
        "sorted, and only on characters"
    );
    assert_eq!(
        stops("ab", &Metrics::default()),
        [0, 1, 2],
        "no boundaries: characters"
    );
    assert_eq!(stops("", &Metrics::default()), [0], "empty");
}

#[test]
fn arrows_move_by_grapheme_and_stop_at_the_ends() {
    let text = "ae\u{301}b";
    let none = Modifiers::NONE;
    assert_eq!(
        moved(text, 1, NamedKey::ArrowRight, none),
        4,
        "over the accented e"
    );
    assert_eq!(moved(text, 4, NamedKey::ArrowLeft, none), 1, "back over it");
    assert_eq!(moved(text, 5, NamedKey::ArrowRight, none), 5, "at the end");
    assert_eq!(moved(text, 0, NamedKey::ArrowLeft, none), 0, "at the start");
    assert_eq!(moved(text, 2, NamedKey::Home, none), 0, "home");
    assert_eq!(moved(text, 2, NamedKey::End, none), 5, "end");
}

#[test]
fn control_or_alt_arrows_move_by_word_between_spaces() {
    let text = "buy  10 btc";
    // Offsets: "buy" 0..3, spaces 3..5, "10" 5..7, space 7, "btc" 8..11.
    let cases = [
        (0, NamedKey::ArrowRight, 5, "to the next word"),
        (1, NamedKey::ArrowRight, 5, "from inside a word"),
        (3, NamedKey::ArrowRight, 5, "from the spaces"),
        (8, NamedKey::ArrowRight, 11, "past the last word"),
        (11, NamedKey::ArrowLeft, 8, "to the last word's start"),
        (9, NamedKey::ArrowLeft, 8, "from inside it"),
        (8, NamedKey::ArrowLeft, 5, "to the word before"),
        (5, NamedKey::ArrowLeft, 0, "over the spaces"),
        (2, NamedKey::ArrowLeft, 0, "to the first word's start"),
        (0, NamedKey::ArrowLeft, 0, "at the start"),
    ];
    for (from, named, to, case) in cases {
        assert_eq!(moved(text, from, named, WORD), to, "{case}");
    }
    assert_eq!(
        moved(text, 0, NamedKey::ArrowRight, Modifiers::ALT),
        5,
        "Alt"
    );
    assert_eq!(
        moved("   ", 0, NamedKey::ArrowRight, WORD),
        3,
        "only spaces"
    );
    assert_eq!(
        moved("  ab", 4, NamedKey::ArrowLeft, WORD),
        2,
        "after leading spaces"
    );
}

#[test]
fn shift_extends_the_selection_and_an_arrow_collapses_it() {
    let text = "abcd";
    let shift = Modifiers::SHIFT;
    let (caret, _) = apply(text, Caret::at(1), &press(NamedKey::ArrowRight, shift));
    assert_eq!(
        caret,
        Caret {
            caret: 2,
            anchor: 1
        },
        "one selected"
    );
    let (caret, _) = apply(text, caret, &press(NamedKey::End, shift));
    assert_eq!(
        caret,
        Caret {
            caret: 4,
            anchor: 1
        },
        "to the end"
    );
    let selected = Caret {
        caret: 3,
        anchor: 1,
    };
    let (left, _) = apply(text, selected, &press(NamedKey::ArrowLeft, Modifiers::NONE));
    assert_eq!(left, Caret::at(1), "left collapses to the start");
    let (right, _) = apply(
        text,
        selected,
        &press(NamedKey::ArrowRight, Modifiers::NONE),
    );
    assert_eq!(right, Caret::at(3), "right collapses to the end");
    let backwards = Caret {
        caret: 1,
        anchor: 3,
    };
    let (right, _) = apply(
        text,
        backwards,
        &press(NamedKey::ArrowRight, Modifiers::NONE),
    );
    assert_eq!(
        right,
        Caret::at(3),
        "the end, whichever way it was selected"
    );
}

#[test]
fn backspace_and_delete_remove_a_grapheme_a_word_or_the_selection() {
    let edited = |text: &str, caret: Caret, named: NamedKey, modifiers: Modifiers| {
        let (caret, edited) = apply(text, caret, &press(named, modifiers));
        (edited.change.map(|change| change.text), caret.caret)
    };
    let text = "ae\u{301}b";
    let cases: [DeleteCase; 7] = [
        (Caret::at(4), BACK, NONE, Some("ab"), 1, "the accented e"),
        (Caret::at(1), DELETE, NONE, Some("ab"), 1, "forward"),
        (Caret::at(0), BACK, NONE, None, 0, "nothing before"),
        (Caret::at(5), DELETE, NONE, None, 5, "nothing after"),
        (selected(0, 4), DELETE, NONE, Some("b"), 0, "selection"),
        (selected(5, 1), BACK, NONE, Some("a"), 1, "selection back"),
        (Caret::at(5), BACK, WORD, Some(""), 0, "a word"),
    ];
    for (caret, named, modifiers, expected, after, case) in cases {
        let (_, used) = apply(text, caret, &press(named, modifiers));
        assert!(
            used.used,
            "{case}: an edit key, even with nothing to delete"
        );
        let (text, caret) = edited(text, caret, named, modifiers);
        assert_eq!(text.as_deref(), expected, "{case}");
        assert_eq!(caret, after, "{case}: the caret");
    }
    let (words, caret) = edited("buy 10", Caret::at(6), NamedKey::Backspace, WORD);
    assert_eq!((words.as_deref(), caret), (Some("buy "), 4), "one word");
    let (words, caret) = edited("buy 10", Caret::at(0), NamedKey::Delete, WORD);
    assert_eq!(
        (words.as_deref(), caret),
        (Some("10"), 0),
        "a word and its space"
    );
    assert_eq!(
        apply("ab", Caret::at(1), &press(BACK, NONE))
            .1
            .change
            .map(|change| change.kind),
        Some(EditKind::Backspace),
        "backspace kind"
    );
    assert_eq!(
        apply("ab", Caret::at(1), &press(DELETE, NONE))
            .1
            .change
            .map(|change| change.kind),
        Some(EditKind::Delete),
        "delete kind"
    );
    assert_eq!(
        apply("ab", selected(0, 1), &press(BACK, NONE))
            .1
            .change
            .map(|change| change.kind),
        Some(EditKind::Replace),
        "selection delete kind"
    );
}

#[test]
fn commands_select_all_copy_and_cut() {
    let text = "btc usd";
    let (all, edited) = apply(text, Caret::at(2), &command("a"));
    assert_eq!(
        all,
        Caret {
            caret: 7,
            anchor: 0
        },
        "select all"
    );
    assert!(edited.used, "select all is used");
    let selected = Caret {
        caret: 3,
        anchor: 0,
    };
    let (caret, copy) = apply(text, selected, &command("c"));
    assert_eq!(copy.copied.as_deref(), Some("btc"), "copied");
    assert_eq!(
        (copy.change, caret),
        (None, selected),
        "copying changes nothing"
    );
    let (caret, cut) = apply(text, selected, &command("X"));
    assert_eq!(
        cut.copied.as_deref(),
        Some("btc"),
        "cut copies, whatever the case"
    );
    assert_eq!(
        cut.change.as_ref().map(|change| change.text.as_str()),
        Some(" usd"),
        "and removes"
    );
    assert_eq!(caret, Caret::at(0), "the caret where the cut was");
    let (_, nothing) = apply(text, Caret::at(1), &command("c"));
    assert_eq!(nothing, Edited::default(), "copy with nothing selected");
    let (_, nothing) = apply(text, Caret::at(1), &command("x"));
    assert_eq!(nothing, Edited::default(), "cut with nothing selected");
    let meta = KeyEvent {
        modifiers: Modifiers::META,
        ..command("a")
    };
    assert_eq!(apply(text, Caret::at(0), &meta).0, all, "Command+A");
    let (_, other) = apply(text, Caret::at(0), &command("z"));
    assert_eq!(other, Edited::default(), "another letter");
}

#[test]
fn keys_that_dont_edit_are_not_used() {
    let not_edits = [
        press(NamedKey::Enter, Modifiers::NONE),
        press(NamedKey::Tab, Modifiers::NONE),
        press(NamedKey::ArrowUp, Modifiers::NONE),
        KeyEvent {
            modifiers: Modifiers::NONE,
            ..command("a")
        },
        KeyEvent {
            key: Key::Other,
            ..command("a")
        },
    ];
    for event in not_edits {
        let (caret, edited) = apply("ab", Caret::at(1), &event);
        assert_eq!(
            (caret, edited),
            (Caret::at(1), Edited::default()),
            "{event:?}"
        );
    }
}

#[test]
fn replacing_inserts_at_the_caret_or_over_the_selection() {
    let (text, caret) = replace("ab", Caret::at(1), "é");
    assert_eq!((text.as_str(), caret), ("aéb", Caret::at(3)), "inserted");
    let (text, caret) = replace(
        "abcd",
        Caret {
            caret: 3,
            anchor: 1,
        },
        "x",
    );
    assert_eq!(
        (text.as_str(), caret),
        ("axd", Caret::at(2)),
        "over the selection"
    );
}

#[test]
fn a_caret_moves_into_text_that_shrank_under_it() {
    let caret = Caret {
        caret: 9,
        anchor: 2,
    };
    assert_eq!(
        caret.within("aé"),
        Caret {
            caret: 3,
            anchor: 1
        },
        "end, and the é's start"
    );
    assert_eq!(Caret::at(0).within(""), Caret::at(0), "empty");
    assert!(caret.has_selection(), "a selection");
    assert_eq!(caret.selection(), (2, 9), "in order");
}

#[test]
fn command_with_an_arrow_goes_to_the_start_or_the_end() {
    assert_eq!(
        moved("buy 10", 3, NamedKey::ArrowLeft, Modifiers::META),
        0,
        "start"
    );
    assert_eq!(
        moved("buy 10", 3, NamedKey::ArrowRight, Modifiers::META),
        6,
        "end"
    );
    let shift = Modifiers {
        shift: true,
        ..Modifiers::META
    };
    let (caret, _) = apply("buy 10", Caret::at(3), &press(NamedKey::ArrowRight, shift));
    assert_eq!(caret, selected(6, 3), "selecting to the end");
}

#[test]
fn a_key_that_types_is_no_command() {
    let typing = |text: &str, own: &str, modifiers: Modifiers| KeyEvent {
        key: Key::Character(text.into()),
        unmodified: Key::Character(own.into()),
        state: KeyState::Pressed,
        modifiers,
    };
    let alt_gr = Modifiers {
        control: true,
        ..Modifiers::ALT
    };
    let keys = [
        typing("a", "a", Modifiers::NONE),
        typing("ą", "a", alt_gr),
        typing("ç", "c", alt_gr),
    ];
    for event in keys {
        let (caret, edited) = apply("abc", Caret::at(1), &event);
        assert_eq!(
            (caret, edited),
            (Caret::at(1), Edited::default()),
            "{event:?}"
        );
    }
}

#[test]
fn letters_fold_to_lower_case_in_the_blocks_layouts_use() {
    let cases = [
        ('A', 'a', "ASCII's first capital"),
        ('Z', 'z', "and its last"),
        ('@', '@', "before the ASCII capitals"),
        ('[', '[', "after them"),
        ('a', 'a', "a small letter"),
        ('À', 'à', "Latin-1's first capital"),
        ('Ö', 'ö', "before the multiplication sign"),
        ('×', '×', "the multiplication sign has no case"),
        ('Ø', 'ø', "after it"),
        ('Þ', 'þ', "Latin-1's last capital"),
        ('ß', 'ß', "sharp s, a small letter"),
        ('Α', 'α', "Greek's first capital"),
        ('Ρ', 'ρ', "before the gap"),
        ('Σ', 'σ', "after it"),
        ('Ω', 'ω', "Greek's last capital"),
        ('Ѐ', 'ѐ', "Cyrillic's first capital"),
        ('Џ', 'џ', "the last of the first block"),
        ('А', 'а', "the basic capitals"),
        ('Я', 'я', "and their last"),
        ('Ā', 'ā', "Latin Extended-A's first capital"),
        ('ā', 'ā', "and its small letter"),
        ('Č', 'č', "Croatian"),
        ('Į', 'į', "the last even capital before İ"),
        ('İ', 'İ', "İ has no pair one apart"),
        ('ı', 'ı', "nor has ı"),
        ('Ķ', 'ķ', "the last even capital before the odd run"),
        ('Ĺ', 'ĺ', "the first odd capital"),
        ('Ň', 'ň', "and the last of that run"),
        ('ň', 'ň', "a small letter in the odd run"),
        ('Ŋ', 'ŋ', "the even run again"),
        ('Ő', 'ő', "Hungarian"),
        ('Ŷ', 'ŷ', "the last of that run"),
        ('Ÿ', 'Ÿ', "Ÿ, whose small letter is in Latin-1"),
        ('Ź', 'ź', "the last odd run"),
        ('Ž', 'ž', "and its last capital"),
        ('ſ', 'ſ', "long s, past the pairs"),
        ('Ґ', 'ґ', "Ukrainian"),
        ('ς', 'σ', "the final sigma"),
    ];
    for (letter, lower, case) in cases {
        assert_eq!(lower_case(letter), lower, "{case}");
    }
}
