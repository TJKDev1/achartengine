//! Series: what draws a dataset on a chart, such as candles or a line, and where it is shown
//! (ADR 0065).
//!
//! The graph keeps each series so that its edits share the undo history and the journal with
//! the host's other edits, as drawings do. It stores the settings without reading them: only the
//! series' plugin knows what the bytes mean. It doesn't run series either. It queues the changes
//! of the outputs each series is bound to, and the host takes them and feeds the series.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::OutputPort;
use crate::chart::{ChartId, Owner};

/// A series, by the id the graph gave it.
///
/// Ids go up in the order series are added, stay below [`MAX_SERIES_ID`] and aren't handed out
/// again. A series an undo puts back gets its old id, so hit targets and the app can name a
/// series by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub u64);

impl fmt::Display for SeriesId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "series {}", self.0)
    }
}

/// The bound every series id stays below, for the same reason as
/// [`MAX_CHART_ID`](crate::MAX_CHART_ID): 2^53 is the largest integer every JSON reader keeps
/// exactly.
pub const MAX_SERIES_ID: u64 = 1 << 53;

/// Names a pane of a chart. It stays the same when panes move or others are removed.
///
/// Panes are app state (ADR 0018), so the graph keeps a pane id in a [`Placement`] without
/// reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PaneId(pub u64);

/// Names a y-axis of a chart, unique across all its panes. A series keeps the id of the axis
/// whose scale places its values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AxisId(pub u64);

/// Where a series is shown: a chart, a pane of it and an axis of the pane.
///
/// The graph checks that it has the chart. It keeps the pane and the axis without reading them,
/// since the app holds the panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Placement {
    /// The chart.
    pub chart: ChartId,
    /// The pane of the chart.
    pub pane: PaneId,
    /// The axis of the pane whose scale places the series' values.
    pub axis: AxisId,
}

/// A series: its kind, its settings, the outputs it reads, its owner and where it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    /// The kind, such as `chart.candles`. A host turns it into the series that reads
    /// [`settings`](Self::settings), as a factory turns a node's kind into a node. The graph
    /// keeps a series whose kind the app doesn't have.
    pub kind: String,
    /// The settings, encoded as MessagePack, as a workspace saves them.
    pub settings: Vec<u8>,
    /// The schema version used to resolve these settings, or `None` if unknown. Workspaces
    /// before format version 8 did not record it.
    pub settings_version: Option<u32>,
    /// The output each input of the series is bound to, the main input first. The graph doesn't
    /// check them: an output with no dataset, such as one of a removed node, has no rows, and
    /// the host checks each output's schema against the series' input.
    pub inputs: Vec<OutputPort>,
    /// The chart or window the series belongs to, or `None`. Removing the chart or the window
    /// removes the series, and the owner decides which settings layers reach it (ADR 0062).
    pub owner: Option<Owner>,
    /// Where the series is shown, in any number of charts. Removing a chart takes it out of
    /// the placements of every series.
    pub placements: Vec<Placement>,
}

impl Series {
    /// Whether one of the series' placements is on `chart`.
    pub(crate) fn is_placed_on(&self, chart: ChartId) -> bool {
        self.placements
            .iter()
            .any(|placement| placement.chart == chart)
    }
}

/// Why the graph refused a series edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesError {
    /// The graph has no series with this id.
    NoSuchSeries(SeriesId),
    /// The graph has no such chart or window to own the series.
    NoSuchOwner(Owner),
    /// A placement names a chart the graph doesn't have.
    NoSuchChart(ChartId),
    /// [`Graph::move_series`](crate::Graph::move_series) was given a position at or past the
    /// number of series.
    NoSuchPosition(usize),
    /// The graph has handed out every series id below [`MAX_SERIES_ID`].
    IdsExhausted,
}

impl fmt::Display for SeriesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchSeries(series) => write!(f, "the graph has no {series}"),
            Self::NoSuchOwner(owner) => write!(f, "the graph has no {owner} to own a series"),
            Self::NoSuchChart(chart) => write!(f, "the graph has no {chart} to show a series"),
            Self::NoSuchPosition(position) => {
                write!(f, "the graph has no series at position {position}")
            }
            Self::IdsExhausted => write!(f, "the graph has no series ids left"),
        }
    }
}

impl core::error::Error for SeriesError {}
