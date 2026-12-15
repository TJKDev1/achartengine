//! The drawings the graph keeps for the host (ADR 0038).
//!
//! Drawings change no output, but adding, changing and removing one are host edits like the
//! others. The journal records them, so a replay ends with the same drawings. The history takes
//! them back, so one undo walks back through node edits and drawing edits in the order the user
//! made them. Each drawing is on a chart's pane, so removing the chart or the pane removes it
//! in the same undo step (#421).

use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::Graph;
use super::history::InverseEdit;
use crate::chart::ChartId;
use crate::drawing::{Drawing, DrawingError, DrawingId};
use crate::journal::HostEdit;
use crate::series::{AxisId, PaneId};

impl Graph {
    /// Adds `drawing` on top of the others and returns its id.
    ///
    /// # Errors
    ///
    /// [`DrawingError::NoSuchChart`] if the graph doesn't have the chart of the drawing's
    /// placement. Nothing is recorded then.
    pub fn add_drawing(&mut self, drawing: Drawing) -> Result<DrawingId, DrawingError> {
        let chart = drawing.placement.chart;
        let id = DrawingId(self.next_drawing);
        if self.put_drawing(id, drawing) {
            Ok(id)
        } else {
            Err(DrawingError::NoSuchChart(chart))
        }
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

    /// The drawings on pane `pane` of `chart`, each with its axis, `None` for the pane's main
    /// axis, in the order to draw them, as [`drawings`](Self::drawings) gives them.
    pub fn drawings_in_pane(
        &self,
        chart: ChartId,
        pane: PaneId,
    ) -> impl Iterator<Item = (DrawingId, Option<AxisId>, &Drawing)> {
        self.drawings.iter().filter_map(move |(&id, drawing)| {
            let placement = drawing.placement;
            (placement.chart == chart && placement.pane == pane).then_some((
                id,
                placement.axis,
                drawing,
            ))
        })
    }

    /// Removes every drawing that `on` picks, in drawing order, recording each remove, for the
    /// removal of a chart or a pane.
    pub(super) fn remove_drawings_where(&mut self, on: impl Fn(&Drawing) -> bool) {
        let picked: Vec<DrawingId> = self
            .drawings
            .iter()
            .filter(|(_, drawing)| on(drawing))
            .map(|(&id, _)| id)
            .collect();
        for id in picked {
            self.remove_drawing(id);
        }
    }

    /// Whether a drawing is on `chart`.
    pub(super) fn chart_has_drawings(&self, chart: ChartId) -> bool {
        self.drawings
            .values()
            .any(|drawing| drawing.placement.chart == chart)
    }

    /// Puts `drawing` in the graph as `id` and records the edit, for
    /// [`add_drawing`](Self::add_drawing) and for an undo or a replay of an add. Returns
    /// `false`, changing nothing, if `id` is taken or the graph doesn't have the drawing's
    /// chart.
    pub(super) fn put_drawing(&mut self, id: DrawingId, drawing: Drawing) -> bool {
        if self.drawings.contains_key(&id) || !self.charts.contains_key(&drawing.placement.chart) {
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
