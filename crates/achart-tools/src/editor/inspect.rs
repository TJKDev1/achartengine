//! Inspect: which drawing drew a point of a pane, with the command and its tokens (ADR 0093).
//!
//! A normal [`Editor::draw`] builds its layer with no record of which drawing drew what.
//! [`Editor::inspect`] draws the pane's drawings again, noting where each drawing's commands
//! start, finds the command on top at the point with [`topmost`], and names the drawing whose
//! commands hold it.

use achart_core::{DrawingId, Graph};
use achart_draw::inspect::{Probe, tokens, topmost};
use achart_draw::theme::Token;
use achart_draw::{Color, Command, Paint, Point};
use alloc::string::String;
use alloc::vec::Vec;

use super::{Editor, Plot};
use crate::{Tool, ToolError};

/// What drew a point of a pane's drawings, from [`Editor::inspect`].
#[derive(Clone, Debug, PartialEq)]
pub struct InspectedDrawing {
    /// The drawing, or `None` for a new one being placed, which isn't in the graph yet.
    pub drawing: Option<DrawingId>,
    /// The kind of the tool that drew it.
    pub tool: String,
    /// The command on top at the point.
    pub command: Command,
    /// The theme tokens the command draws with, its colour first
    /// ([`achart_draw::inspect::tokens`]).
    pub tokens: Vec<Token>,
    /// The colour the drawing's state gave the command: its colour when that is a literal one
    /// and not a token. Tools draw with the drawing tokens of the theme unless the user gave a
    /// drawing a colour of its own, which its state keeps (ADR 0038's amendment for #212).
    pub picked: Option<Color>,
}

/// A drawing whose commands an inspect draw marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Marked {
    /// A drawing of the graph.
    Drawing(DrawingId),
    /// The new drawing being placed, which isn't in the graph yet.
    Placing,
}

impl Editor {
    /// What drew `point` of the drawings on `plot`'s pane, drawn as [`draw`](Self::draw) draws
    /// them with `tools`: the drawing, its tool, the command on top there, its tokens, and the
    /// colour the user picked for it if it drew with one. `None` if no drawing's command covers
    /// the point. `probe` gives the theme and the text measurer the layer is drawn with.
    ///
    /// It draws the drawings again, noting where each one's commands start, which a normal draw
    /// doesn't. Drawings lie over the series, so a host that draws this layer over a chart calls
    /// `inspect` before it inspects the chart under the point.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn inspect(
        &self,
        graph: &Graph,
        tools: &[&dyn Tool],
        (plot, point): (&Plot<'_>, Point),
        probe: &Probe<'_>,
    ) -> Result<Option<InspectedDrawing>, ToolError> {
        let mut marks = Vec::new();
        let layer = self.draw_marked(graph, tools, plot, Some(&mut marks))?;
        let Some(found) = topmost(&layer.commands, point, probe) else {
            return Ok(None);
        };
        let Some(marked) = drawing_at(&marks, found.index) else {
            return Ok(None);
        };
        let (drawing, tool) = match marked {
            Marked::Drawing(id) => (Some(id), graph.drawing(id).map(|drawing| &drawing.tool)),
            Marked::Placing => (None, self.gesture.as_ref().map(|gesture| &gesture.tool)),
        };
        Ok(tool.map(|tool| InspectedDrawing {
            drawing,
            tool: tool.clone(),
            tokens: tokens(found.command),
            picked: picked(found.command),
            command: found.command.clone(),
        }))
    }
}

/// The drawing whose commands hold the command at `index`: the last one marked at or before
/// it. A drawing that drew nothing is followed by one marked at the same index, which wins.
fn drawing_at(marks: &[(usize, Marked)], index: usize) -> Option<Marked> {
    marks
        .iter()
        .rev()
        .find(|(start, _)| *start <= index)
        .map(|(_, drawing)| *drawing)
}

/// The literal colour `command` draws with, if it draws with one. A clip has none.
fn picked(command: &Command) -> Option<Color> {
    let paint = match command {
        Command::FillRects { color, .. }
        | Command::FillTriangles { color, .. }
        | Command::Text { color, .. }
        | Command::Shadow { color, .. } => *color,
        Command::Segments { stroke, .. }
        | Command::Polyline { stroke, .. }
        | Command::StrokeRects { stroke, .. } => stroke.color,
        Command::Clip { .. } => return None,
    };
    match paint {
        Paint::Color(color) => Some(color),
        Paint::Token(_) | Paint::Raised(..) | Paint::Surface(_) => None,
    }
}

#[cfg(test)]
mod tests;
