//! The placements of the drawings of a file from before drawings had them (#421, ADR 0066).
//!
//! Versions 1 to 6, and version 7 files written before #421, save a drawing as its tool and its
//! state alone. Such a drawing goes on the first chart of the layout with the lowest key, in
//! reading order, on that chart's top pane and the pane's main axis. Before version 5 a file has
//! one chart, so its drawings go on it. A file with no layout gets a window of one chart with
//! the default panes to hold them, so a read loses no drawing.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use achart_core::{
    ChartState, Drawing, DrawingId, DrawingPlacement, SavedEdit, SavedGraph, WindowId,
};
use achart_view::{Chart, ChartId, ChartLayout, ChartRange, PaneId, PaneLayout};

use super::ID_BOUND;
use crate::{ReadError, SavedWindow};

/// The placement a drawing gets when it is read without one, until [`place_drawings`] gives it
/// its own. No file can name it: chart ids stay below 2^53.
pub(super) const UNPLACED: DrawingPlacement = DrawingPlacement {
    chart: ChartId(u64::MAX),
    pane: PaneId(u64::MAX),
    axis: None,
};

/// Gives every drawing of `graph` and of its history that was read without a placement the
/// placement the module docs describe, and makes the steps to redo remove those drawings before
/// they remove their chart ([`remove_drawings_first`]). `windows` are the file's, with the graph's
/// chart ids, and a window joins them if none has a layout. `path` names the drawings in an
/// error.
///
/// A file has placements on every drawing or on none: each engine that writes a placement
/// writes all of them.
///
/// # Errors
///
/// [`ReadError::Field`] if some drawings have a placement and others don't, or the file has no
/// layout and no window or chart id is left below 2^53 for the one that would hold them.
pub(super) fn place_drawings(
    graph: &mut SavedGraph,
    windows: &mut Vec<SavedWindow>,
    path: &str,
) -> Result<(), ReadError> {
    let (mut placed, mut unplaced) = (false, false);
    visit_drawings(graph, |drawing| {
        if drawing.placement == UNPLACED {
            unplaced = true;
        } else {
            placed = true;
        }
    });
    if !unplaced {
        return Ok(());
    }
    if placed {
        return Err(ReadError::Field {
            path: path.into(),
            expected: "a placement on every drawing, in the history too, or on none",
        });
    }
    let placement = match first_chart(windows) {
        Some(placement) => placement,
        None => chart_for_drawings(graph, windows, path)?,
    };
    visit_drawings(graph, |drawing| drawing.placement = placement);
    let there: BTreeSet<DrawingId> = (0..graph.drawings.len())
        .map(|number| DrawingId(u64::try_from(number).unwrap_or(u64::MAX)))
        .collect();
    remove_drawings_first(&mut graph.history.redo, placement.chart, &there);
    Ok(())
}

/// Calls `visit` with each drawing of `graph` and each one an edit of its history puts back.
fn visit_drawings(graph: &mut SavedGraph, mut visit: impl FnMut(&mut Drawing)) {
    for drawing in &mut graph.drawings {
        visit(drawing);
    }
    let history = &mut graph.history;
    for edit in history
        .undo
        .iter_mut()
        .chain(&mut history.redo)
        .flat_map(|step| &mut step.edits)
    {
        if let SavedEdit::AddDrawing { drawing, .. } = edit {
            visit(drawing);
        }
    }
}

/// The top pane of the first chart, in reading order, of the layout with the lowest key, on the
/// pane's main axis, or `None` if no window has a layout.
fn first_chart(windows: &[SavedWindow]) -> Option<DrawingPlacement> {
    let layout = windows
        .iter()
        .filter_map(|window| Some((window.key, window.layout.as_ref()?)))
        .min_by_key(|&(key, _)| key)?
        .1;
    let charts = layout.charts();
    let &(chart, state) = charts.first()?;
    let pane = state.panes.panes().first()?;
    Some(DrawingPlacement {
        chart,
        pane: pane.id,
        axis: None,
    })
}

/// Adds a window to `graph` and `windows` that holds one new chart with the default panes and
/// shows every row, and returns its top pane on the main axis, for the drawings of a file with
/// no layout. The window's id is one above every window `graph` has or its history names, and
/// the chart's is [`SavedGraph::next_chart_id`].
fn chart_for_drawings(
    graph: &mut SavedGraph,
    windows: &mut Vec<SavedWindow>,
    path: &str,
) -> Result<DrawingPlacement, ReadError> {
    let named = graph
        .history
        .undo
        .iter()
        .chain(&graph.history.redo)
        .flat_map(|step| &step.edits);
    let top = graph
        .windows
        .iter()
        .map(|window| window.0)
        .chain(named.filter_map(|edit| {
            if let SavedEdit::AddWindow { id } | SavedEdit::RemoveWindow { id } = edit {
                Some(id.0)
            } else {
                None
            }
        }))
        .max();
    let window = top.map_or(Some(0), |top| top.checked_add(1));
    let chart = graph.next_chart_id();
    let (Some(window), true) = (window.filter(|&id| id < ID_BOUND), chart.0 < ID_BOUND) else {
        return Err(ReadError::Field {
            path: path.into(),
            expected: "drawings that a new window and chart below 2^53 can hold",
        });
    };
    let panes = PaneLayout::default();
    let pane = panes.panes().first().map_or(PaneId(0), |pane| pane.id);
    graph.windows.insert(WindowId(window));
    graph.charts.insert(
        chart,
        ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: WindowId(window),
        },
    );
    let layout = ChartLayout::single(
        chart,
        Chart {
            range: ChartRange::All,
            panes,
            link: None,
        },
    );
    windows.push(SavedWindow::new(window, Some(layout), Vec::new()));
    Ok(DrawingPlacement {
        chart,
        pane,
        axis: None,
    })
}

/// Makes `steps`, the history's steps to redo, remove each drawing on `chart` right before the
/// edit that removes the chart, as a live graph records a close. Without that, the graph
/// refuses to remove a chart with a drawing on it, and the redo fails.
///
/// A step to redo that removes the chart is the user closing it, so its drawings go with it.
/// The steps to undo are left as they are: one that removes the chart takes back opening it,
/// which before #421 left the drawings alone, and removing them there would let an undo and a
/// new edit lose them. A load cuts such a step with the steps older than it instead, and says
/// so ([`HistoryDropped::Mismatched`](achart_core::HistoryDropped::Mismatched)).
///
/// `there` are the drawings the graph has, all on `chart`. It walks the steps as a redo runs
/// them, the next first, keeping track of which drawings are there: an edit that puts a drawing
/// back puts it on `chart` too, since a read gave it the same placement. A step this doesn't
/// fit, such as one that puts a drawing back while `chart` is gone, fails the check a load
/// makes, which cuts it with the steps past it and says so.
fn remove_drawings_first(
    steps: &mut [achart_core::SavedStep],
    chart: ChartId,
    there: &BTreeSet<DrawingId>,
) {
    let mut there = there.clone();
    for step in steps.iter_mut().rev() {
        for edit in core::mem::take(&mut step.edits) {
            if let SavedEdit::AddDrawing { id, .. } = &edit {
                there.insert(*id);
            } else if let SavedEdit::RemoveDrawing { id } = &edit {
                there.remove(id);
            } else if edit == (SavedEdit::RemoveChart { id: chart }) {
                step.edits.extend(
                    core::mem::take(&mut there)
                        .into_iter()
                        .map(|id| SavedEdit::RemoveDrawing { id }),
                );
            }
            step.edits.push(edit);
        }
    }
}
