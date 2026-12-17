//! What `Ui` keeps for each widget between trees, by the widget's key.

use alloc::collections::BTreeMap;
use alloc::string::String;

use crate::Key;
use crate::edit::Caret;
use crate::history::History;

/// The state of text fields and scrolling widgets, by key.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct State {
    fields: BTreeMap<Key, Field>,
    scrolls: BTreeMap<Key, f32>,
}

/// A text or number field's caret, composing, scroll, undo history and, for a number field,
/// what the user typed that hasn't been read yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Field {
    pub(crate) caret: Caret,
    pub(crate) preedit: Option<Preedit>,
    /// True while a preedit is shown, and across the empty preedit desktop backends send right
    /// before an input-method commit so the commit still counts as an IME commit.
    pub(crate) composing: bool,
    pub(crate) scroll: f32,
    pub(crate) draft: Option<String>,
    pub(crate) history: History,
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

    pub(crate) fn existing_field_mut(&mut self, key: Key) -> Option<&mut Field> {
        self.fields.get_mut(&key)
    }

    /// Ends any open edit run on the field with `key`.
    pub(crate) fn break_run(&mut self, key: Key) {
        if let Some(field) = self.fields.get_mut(&key) {
            field.history.break_run();
        }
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
            field.composing = false;
        }
    }
}
