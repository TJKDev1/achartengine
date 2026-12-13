//! The settings layers the graph keeps for the host (ADR 0062).
//!
//! A node's settings resolve from a stack of layers, and its description holds the result. The
//! graph keeps the layers beside the descriptions, so an undo puts a layer back with the
//! replaces its edit made. It reads neither a layer's key nor its values: the host resolves.
//! It does read a layer's scope, so removing a chart, a window, a node or a series takes the
//! layers scoped to it.

use alloc::vec::Vec;
use core::fmt;

use crate::NodeId;
use crate::chart::{ChartId, WindowId};
use crate::series::SeriesId;

/// What a settings layer applies to: the whole workspace, or one chart, window, node or series
/// of the graph, by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayerScope {
    /// The workspace, which lasts as long as the graph.
    Workspace,
    /// A chart.
    Chart(ChartId),
    /// A window.
    Window(WindowId),
    /// A node.
    Node(NodeId),
    /// A series (ADR 0065). Its layers come before its owner's, as
    /// [`Graph::series_layer_scopes`](crate::Graph::series_layer_scopes) lists them.
    Series(SeriesId),
}

impl fmt::Display for LayerScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Workspace => write!(f, "the workspace"),
            Self::Chart(chart) => chart.fmt(f),
            Self::Window(window) => window.fmt(f),
            Self::Node(node) => node.fmt(f),
            Self::Series(series) => series.fmt(f),
        }
    }
}

/// A settings layer as the graph keeps it, under a key the host chooses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsLayer {
    /// What the layer applies to. The key may name it too, but the graph reads only this:
    /// removing the chart, window, node or series takes the layer.
    pub scope: LayerScope,
    /// The settings version the values were written for.
    pub version: u32,
    /// The values, in bytes the graph doesn't read.
    pub values: Vec<u8>,
}

impl fmt::Display for SettingsLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "on {}, for settings version {}",
            self.scope, self.version
        )
    }
}

/// Why the graph refused a settings layer edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerError {
    /// The key is empty.
    EmptyKey,
    /// The graph has no such chart, window, node or series for the layer to apply to.
    NoSuchScope(LayerScope),
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyKey => write!(f, "a settings layer needs a key"),
            Self::NoSuchScope(scope) => write!(f, "the graph has no {scope} for a layer"),
        }
    }
}

impl core::error::Error for LayerError {}

/// `bytes` as lowercase hex, for a key in a sentence.
pub(crate) struct Hex<'a>(pub &'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}
