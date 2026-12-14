//! What `Ui` keeps for each widget between trees, by the widget's key.

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::Key;
use crate::edit::Caret;

/// The state of text fields and scrolling widgets, by key.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    fields: BTreeMap<Key, Field>,
    scrolls: BTreeMap<Key, f32>,
}

/// A text or number field's caret, composing, scroll and, for a number field, what the user
/// typed that hasn't been read yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Field {
    pub(crate) caret: Caret,
    pub(crate) preedit: Option<Preedit>,
    pub(crate) scroll: f32,
    pub(crate) draft: Option<String>,
}

/// The text the input method is composing, and its cursor in that text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preedit {
    pub(crate) text: String,
    pub(crate) cursor: Option<(usize, usize)>,
}

impl State {
    pub(crate) fn field(&self, key: Key) -> Option<&Field> {
        self.fields.get(&key)
    }

    pub(crate) fn field_mut(&mut self, key: Key) -> &mut Field {
        self.fields.entry(key).or_default()
    }

    /// How far the widget with `key` has scrolled, 0 if it hasn't.
    pub(crate) fn scroll(&self, key: Key) -> f32 {
        self.scrolls.get(&key).copied().unwrap_or(0.0)
    }

    pub(crate) fn set_scroll(&mut self, key: Key, offset: f32) {
        self.scrolls.insert(key, offset);
    }

    /// Forgets every widget `seen` doesn't hold.
    pub(crate) fn keep(&mut self, seen: impl Fn(Key) -> bool) {
        self.fields.retain(|&key, _| seen(key));
        self.scrolls.retain(|&key, _| seen(key));
    }

    /// Ends composing in every field.
    pub(crate) fn end_composing(&mut self) {
        for field in self.fields.values_mut() {
            field.preedit = None;
        }
    }
}
