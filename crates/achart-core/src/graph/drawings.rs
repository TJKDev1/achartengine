//! The drawings the graph keeps for the host (ADR 0038).
//!
//! Drawings change no output, but adding, changing and removing one are host edits like the
//! others. The journal records them, so a replay ends with the same drawings. The history takes
//! them back, so one undo walks back through node edits and drawing edits in the order the user
//! made them.

use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::Graph;
use super::history::InverseEdit;
use crate::drawing::{Drawing, DrawingId};
use crate::journal::HostEdit;

impl Graph {
    /// Adds `drawing` on top of the others and returns its id.
    pub fn add_drawing(&mut self, drawing: Drawing) -> DrawingId {
        let id = DrawingId(self.next_drawing);
        self.put_drawing(id, drawing);
        id
    }

    /// Replaces the state of drawing `id` with `state`, as when the user moves one of its
    /// handles. Returns `false` if there is no such drawing.
    pub fn set_drawing_state(&mut self, id: DrawingId, state: Vec<u8>) -> bool {
        let Some(drawing) = self.drawings.get_mut(&id) else {
            return false;
        };
        let old = mem::replace(&mut drawing.state, state.clone());
        self.record(
            HostEdit::SetDrawing { id, state },
            vec![InverseEdit::SetDrawing { id, state: old }],
        );
        true
    }

    /// Takes drawing `id` off the chart and returns it, or `None` if there is no such drawing.
    pub fn remove_drawing(&mut self, id: DrawingId) -> Option<Drawing> {
        let drawing = self.drawings.remove(&id)?;
        self.record(
            HostEdit::RemoveDrawing { id },
            vec![InverseEdit::AddDrawing {
                id,
                drawing: drawing.clone(),
            }],
        );
        Some(drawing)
    }

    /// Drawing `id`, if the graph has it.
    #[must_use]
    pub fn drawing(&self, id: DrawingId) -> Option<&Drawing> {
        self.drawings.get(&id)
    }

    /// Every drawing with its id, in the order to draw them: the first added first, so later
    /// ones cover it.
    pub fn drawings(&self) -> impl Iterator<Item = (DrawingId, &Drawing)> {
        self.drawings.iter().map(|(&id, drawing)| (id, drawing))
    }

    /// Puts `drawing` in the graph as `id` and records the edit, for
    /// [`add_drawing`](Self::add_drawing) and for an undo or a replay of an add. Returns
    /// `false`, changing nothing, if `id` is taken.
    pub(super) fn put_drawing(&mut self, id: DrawingId, drawing: Drawing) -> bool {
        if self.drawings.contains_key(&id) {
            return false;
        }
        self.next_drawing = self.next_drawing.max(id.0.saturating_add(1));
        self.drawings.insert(id, drawing.clone());
        self.record(
            HostEdit::AddDrawing { id, drawing },
            vec![InverseEdit::RemoveDrawing { id }],
        );
        true
    }
}
