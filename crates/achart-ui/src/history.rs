//! Per-field undo and redo history for text and number fields (#463).

use alloc::collections::VecDeque;
use alloc::string::String;

use crate::edit::Caret;

/// The most undo steps kept for one field: enough for editing a single line while bounding
/// memory in long sessions.
pub(crate) const MAX_STEPS: usize = 100;

/// A field's text and caret before or after one undo step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub(crate) text: String,
    pub(crate) caret: Caret,
}

/// Which kind of edit changed a field's text, so contiguous typing or deleting coalesces into
/// one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    /// A single character typed outside an input-method composition.
    Insert,
    /// Backspace with nothing selected.
    Backspace,
    /// Delete with nothing selected.
    Delete,
    /// The first preedit clearing a selection before an input-method commit.
    PreeditSelection,
    /// An input-method commit after a preedit.
    ImeCommit,
    /// A cut, a paste, or another replacement that stands as its own step.
    Replace,
}

/// An open run of contiguous edits that share one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    /// Contiguous single-character typing, expecting the next character at `caret`.
    Insert { caret: usize },
    /// Contiguous Backspace presses, expecting the next Backspace at `caret`.
    Backspace { caret: usize },
    /// Contiguous Delete presses, expecting the next Delete at `caret`.
    Delete { caret: usize },
    /// A selection cleared by the first preedit, waiting for the matching commit.
    Composing,
}

/// One field's bounded undo and redo stacks, and the text `Ui` last saw or emitted for it so
/// an external change from the panel clears the history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct History {
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    run: Option<Run>,
    last_text: Option<String>,
}

impl History {
    /// Clears the history when `text` differs from what `Ui` last saw or emitted for this
    /// field.
    pub(crate) fn sync(&mut self, text: &str) {
        if self.last_text.as_deref() != Some(text) {
            self.clear();
        }
    }

    /// Updates the expected text after the field itself reformats or clamps a committed value,
    /// so the next [`sync`](Self::sync) keeps the history.
    pub(crate) fn expect_text(&mut self, text: String) {
        self.last_text = Some(text);
    }

    /// Drops every undo and redo step and forgets the last seen text.
    pub(crate) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.run = None;
        self.last_text = None;
    }

    /// Ends any open typing, deleting or composing run so the next edit starts a new step.
    pub(crate) fn break_run(&mut self) {
        self.run = None;
    }

    /// Records an edit that turned `before` into `after_text` with `after_caret`.
    ///
    /// Contiguous single-character typing, Backspace runs and Delete runs share one step;
    /// every other edit starts a new step. Clears the redo stack and drops the oldest undo
    /// step past [`MAX_STEPS`].
    pub(crate) fn record(
        &mut self,
        before: Snapshot,
        after_text: &str,
        after_caret: Caret,
        kind: EditKind,
    ) {
        self.redo.clear();
        self.last_text = Some(String::from(after_text));
        if self.coalesces(before.caret, kind) {
            self.run = next_run(kind, after_caret);
            return;
        }
        if self.undo.len() >= MAX_STEPS {
            self.undo.pop_front();
        }
        self.undo.push_back(before);
        self.run = next_run(kind, after_caret);
    }

    /// Undoes the last step, saving `current` for redo and returning the snapshot to restore.
    pub(crate) fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let previous = self.undo.pop_back()?;
        self.redo.push_back(current);
        self.run = None;
        self.last_text = Some(previous.text.clone());
        Some(previous)
    }

    /// Redoes the last undone step, saving `current` for undo and returning the snapshot to
    /// restore.
    pub(crate) fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let next = self.redo.pop_back()?;
        self.undo.push_back(current);
        self.run = None;
        self.last_text = Some(next.text.clone());
        Some(next)
    }

    fn coalesces(&self, before: Caret, kind: EditKind) -> bool {
        let Some(run) = self.run else {
            return false;
        };
        match (run, kind) {
            (Run::Insert { caret }, EditKind::Insert)
            | (Run::Backspace { caret }, EditKind::Backspace)
            | (Run::Delete { caret }, EditKind::Delete) => before == Caret::at(caret),
            (Run::Composing, EditKind::ImeCommit) => true,
            (
                Run::Insert { .. } | Run::Backspace { .. } | Run::Delete { .. } | Run::Composing,
                EditKind::Insert
                | EditKind::Backspace
                | EditKind::Delete
                | EditKind::PreeditSelection
                | EditKind::ImeCommit
                | EditKind::Replace,
            ) => false,
        }
    }
}

fn next_run(kind: EditKind, after: Caret) -> Option<Run> {
    match kind {
        EditKind::Insert => Some(Run::Insert { caret: after.caret }),
        EditKind::Backspace => Some(Run::Backspace { caret: after.caret }),
        EditKind::Delete => Some(Run::Delete { caret: after.caret }),
        EditKind::PreeditSelection => Some(Run::Composing),
        EditKind::ImeCommit | EditKind::Replace => None,
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::String;

    use super::{EditKind, History, MAX_STEPS, Snapshot};
    use crate::edit::Caret;

    fn snap(text: &str, caret: usize) -> Snapshot {
        Snapshot {
            text: String::from(text),
            caret: Caret::at(caret),
        }
    }

    #[test]
    fn contiguous_typing_backspace_and_delete_coalesce_by_kind_and_caret() {
        let mut history = History::default();
        history.record(snap("", 0), "a", Caret::at(1), EditKind::Insert);
        history.record(snap("a", 1), "ab", Caret::at(2), EditKind::Insert);
        // Editing at a different position starts a new step even without `break_run`.
        history.record(snap("ab", 0), "xab", Caret::at(1), EditKind::Insert);
        // Deleting backwards starts a new step and coalesces while contiguous.
        history.record(snap("xab", 3), "xa", Caret::at(2), EditKind::Backspace);
        history.record(snap("xa", 2), "x", Caret::at(1), EditKind::Backspace);
        // Deleting backwards at a different offset breaks the Backspace run.
        history.record(snap("yz", 2), "y", Caret::at(1), EditKind::Backspace);
        // Switching to forward Delete starts a new step and coalesces while contiguous.
        history.record(snap("x", 0), "", Caret::at(0), EditKind::Delete);
        history.record(snap("yz", 0), "z", Caret::at(0), EditKind::Delete);
        // Deleting at a different position breaks the Delete run.
        history.record(snap("ab", 1), "a", Caret::at(1), EditKind::Delete);

        assert_eq!(history.undo(snap("a", 1)), Some(snap("ab", 1)), "delete 2");
        assert_eq!(history.undo(snap("ab", 1)), Some(snap("x", 0)), "delete 1");
        assert_eq!(
            history.undo(snap("x", 0)),
            Some(snap("yz", 2)),
            "second backspace run"
        );
        assert_eq!(
            history.undo(snap("yz", 2)),
            Some(snap("xab", 3)),
            "first backspace run"
        );
        assert_eq!(
            history.undo(snap("xab", 3)),
            Some(snap("ab", 0)),
            "insert at 0"
        );
        assert_eq!(
            history.undo(snap("ab", 0)),
            Some(snap("", 0)),
            "first insert run"
        );
        assert_eq!(history.undo(snap("", 0)), None, "stack empty");
    }

    #[test]
    fn selection_breaks_coalescing_and_composing_merges_only_with_ime_commit() {
        let mut history = History::default();
        history.record(snap("", 0), "a", Caret::at(1), EditKind::Insert);
        let selected = Snapshot {
            text: String::from("a"),
            caret: Caret {
                caret: 1,
                anchor: 0,
            },
        };
        history.record(selected.clone(), "b", Caret::at(1), EditKind::Insert);
        assert_eq!(
            history.undo(snap("b", 1)),
            Some(selected),
            "replacing a selection didn't merge into the prior insert"
        );
        assert_eq!(history.undo(snap("a", 1)), Some(snap("", 0)));

        let mut ime = History::default();
        let all = Snapshot {
            text: String::from("btc"),
            caret: Caret {
                caret: 3,
                anchor: 0,
            },
        };
        ime.record(all.clone(), "", Caret::at(0), EditKind::PreeditSelection);
        ime.record(snap("", 0), "eth", Caret::at(3), EditKind::ImeCommit);
        assert_eq!(
            ime.undo(snap("eth", 3)),
            Some(all.clone()),
            "preedit selection and its commit form one step"
        );
        assert_eq!(ime.undo(snap("btc", 3)), None, "only one step");

        // A non-IME edit after a cancelled preedit selection starts a separate step.
        let mut cancelled = History::default();
        cancelled.record(all.clone(), "", Caret::at(0), EditKind::PreeditSelection);
        cancelled.record(snap("", 0), "a", Caret::at(1), EditKind::Insert);
        assert_eq!(
            cancelled.undo(snap("a", 1)),
            Some(snap("", 0)),
            "plain insert did not merge into composing run"
        );
        assert_eq!(cancelled.undo(snap("", 0)), Some(all));
    }

    #[test]
    fn undo_and_redo_round_trip_and_new_edits_clear_redo() {
        let mut history = History::default();
        history.record(snap("", 0), "one", Caret::at(3), EditKind::Replace);
        history.record(snap("one", 3), "two", Caret::at(3), EditKind::Replace);

        assert_eq!(history.undo(snap("two", 3)), Some(snap("one", 3)));
        assert_eq!(history.redo(snap("one", 3)), Some(snap("two", 3)));
        assert_eq!(history.redo(snap("two", 3)), None, "redo empty");

        assert_eq!(history.undo(snap("two", 3)), Some(snap("one", 3)));
        history.record(snap("one", 3), "three", Caret::at(5), EditKind::Replace);
        assert_eq!(
            history.redo(snap("three", 5)),
            None,
            "new edit cleared redo"
        );
    }

    #[test]
    fn sync_keeps_matching_text_and_clears_on_external_replacement() {
        let mut history = History::default();
        history.sync("a");
        history.record(snap("a", 1), "ab", Caret::at(2), EditKind::Insert);
        history.sync("ab");
        history.record(snap("ab", 2), "abc", Caret::at(3), EditKind::Insert);
        history.sync("abc");
        history.record(snap("abc", 3), "xyz", Caret::at(3), EditKind::Replace);
        history.sync("xyz");
        assert_eq!(history.undo(snap("xyz", 3)), Some(snap("abc", 3)));
        assert_eq!(
            history.undo(snap("abc", 3)),
            Some(snap("a", 1)),
            "matching sync kept both history and the open run"
        );
        // Leave both undo and redo non-empty before testing external replacement.
        assert_eq!(history.redo(snap("a", 1)), Some(snap("abc", 3)));

        history.sync("outside");
        assert_eq!(history.undo(snap("outside", 0)), None, "undo cleared");
        assert_eq!(history.redo(snap("outside", 0)), None, "redo cleared");
    }

    #[test]
    fn history_drops_oldest_steps_past_the_cap() {
        let mut history = History::default();
        let total = MAX_STEPS + 5;
        for step in 0..total {
            let before = format!("s{step}");
            let after = format!("s{}", step + 1);
            history.record(
                snap(&before, before.len()),
                &after,
                Caret::at(after.len()),
                EditKind::Replace,
            );
        }
        let mut current = format!("s{total}");
        let mut undone = 0;
        while let Some(previous) = history.undo(snap(&current, current.len())) {
            undone += 1;
            current = previous.text;
        }
        assert_eq!(undone, MAX_STEPS, "capped at MAX_STEPS");
        assert_eq!(current, "s5", "oldest five steps were evicted");
    }
}
