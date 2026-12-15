//! Drawings on a chart, such as trendlines: which tool made each and the state it saved
//! (ADR 0038).
//!
//! The graph keeps them so that drawing edits share the undo history and the journal with the
//! host's other edits. It stores a drawing's state without reading it, as it does a node's
//! settings: only the tool that made it knows what the bytes mean. Each drawing is on one pane
//! of one chart (#421): removing the chart or the pane removes it.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::chart::ChartId;
use crate::series::{AxisId, PaneId};

/// A drawing on a chart, by the id the graph gave it.
///
/// Ids go up in the order drawings are added and aren't handed out again. A drawing an undo puts
/// back gets its old id, and with it its old place in the drawing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawingId(pub u64);

impl fmt::Display for DrawingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "drawing {}", self.0)
    }
}

/// A drawing: the tool that made it, the state the tool saved and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawing {
    /// The tool, by its kind, such as `trendline`. A host turns it into the tool that reads
    /// [`state`](Self::state), as a factory turns a node's kind into a node.
    pub tool: String,
    /// The tool's state, encoded as MessagePack by the tool, as a workspace saves it.
    pub state: Vec<u8>,
    /// The chart and pane the drawing is on, and the axis whose scale places its values.
    pub placement: DrawingPlacement,
}

/// Where a drawing is: a chart, a pane of it, and an axis of the pane or the pane's main axis.
///
/// It mirrors a series' [`Placement`](crate::Placement), with one place instead of several: a
/// drawing's points are times and values on one plot. The graph checks that it has the chart. It
/// keeps the pane and the axis without reading them, since the app holds the panes (ADR 0018).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawingPlacement {
    /// The chart.
    pub chart: ChartId,
    /// The pane of the chart.
    pub pane: PaneId,
    /// The axis of the pane whose scale places the drawing's values, or `None` for the pane's
    /// main axis, its first, so the drawing follows whichever axis that is.
    pub axis: Option<AxisId>,
}

/// Why the graph refused a drawing edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingError {
    /// The drawing's placement names a chart the graph doesn't have.
    NoSuchChart(ChartId),
}

impl fmt::Display for DrawingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchChart(chart) => write!(f, "the graph has no {chart} to show a drawing"),
        }
    }
}

impl core::error::Error for DrawingError {}
