//! The charts and windows the graph keeps for the host (ADR 0062).
//!
//! Which settings layers reach a node depends on its chart, the chart's symbol and timeframe,
//! and the chart's window, so these are graph state, changed by host edits the journal records
//! and an undo takes back. The graph doesn't read a symbol or a timeframe: the app turns them
//! into sources. The graph also keeps each node's owner, the chart or window it belongs to.

use alloc::string::String;
use core::fmt;

use crate::{NodeError, NodeId};

/// A chart, by the id the graph gave it.
///
/// Ids are unique across windows, go up in the order charts are added, stay below
/// [`MAX_CHART_ID`] and aren't handed out again, so an app can key what it keeps for a chart by
/// its id. A chart an undo puts back gets its old id.
///
/// Until #357, `achart-view`'s layouts number their own charts with this type, so an id from a
/// layout and one from the graph don't name the same chart yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChartId(pub u64);

impl fmt::Display for ChartId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "chart {}", self.0)
    }
}

/// A window, by the id the host gave it when it added the window to the graph, below
/// [`MAX_WINDOW_ID`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub u64);

impl fmt::Display for WindowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "window {}", self.0)
    }
}

/// The bound every chart id stays below: 2^53, the integers every JSON reader keeps exactly,
/// as for `achart-workspace`'s window keys.
pub const MAX_CHART_ID: u64 = 1 << 53;

/// The bound every window id stays below, for the same reason as [`MAX_CHART_ID`].
pub const MAX_WINDOW_ID: u64 = 1 << 53;

/// What the graph keeps of a chart: what it shows and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartState {
    /// The symbol, such as `BTCUSDT`, which the app turns into sources.
    pub symbol: String,
    /// The timeframe, such as `1h`, which the app turns into sources too.
    pub timeframe: String,
    /// The window the chart is in.
    pub window: WindowId,
}

impl fmt::Display for ChartState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at {} in {}",
            self.symbol, self.timeframe, self.window
        )
    }
}

/// Why the graph refused a chart edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartError {
    /// The graph has no chart with this id.
    NoSuchChart(ChartId),
    /// The graph has no window with this id, so no chart can be in it.
    NoSuchWindow(WindowId),
    /// The graph has handed out every chart id below [`MAX_CHART_ID`].
    IdsExhausted,
}

impl fmt::Display for ChartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchChart(chart) => write!(f, "the graph has no {chart}"),
            Self::NoSuchWindow(window) => write!(f, "the graph has no {window}"),
            Self::IdsExhausted => write!(f, "the graph has no chart ids left"),
        }
    }
}

impl core::error::Error for ChartError {}

/// The chart, window or node a node belongs to (ADR 0062, ADR 0098). A strategy added on its own
/// has none.
///
/// The host sets it when it adds a node for a chart, a panel for a window or a source for a
/// panel. Removing the owner removes the nodes it owns, and the owner decides which settings
/// layers reach a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Owner {
    /// A chart, such as for an indicator on it.
    Chart(ChartId),
    /// A window, such as for a panel in it.
    Window(WindowId),
    /// A node, such as the panel that a source feeds (ADR 0098). A node owned this way owns
    /// none itself, and a series is never owned this way.
    Node(NodeId),
}

impl fmt::Display for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Chart(chart) => chart.fmt(f),
            Self::Window(window) => window.fmt(f),
            Self::Node(node) => node.fmt(f),
        }
    }
}

/// Why the graph refused to set a node's owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerError {
    /// The graph has no node with this id.
    NoSuchNode(NodeId),
    /// The graph has no such chart, window or node to own the node.
    NoSuchOwner(Owner),
    /// This node would own a node and be owned by one itself, or own itself.
    Nested(NodeId),
}

impl fmt::Display for OwnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchNode(node) => write!(f, "the graph has no {node}"),
            Self::NoSuchOwner(owner) => write!(f, "the graph has no {owner} to own a node"),
            Self::Nested(node) => {
                write!(f, "{node} can't own a node while a node owns it")
            }
        }
    }
}

impl core::error::Error for OwnerError {}

/// Why [`Graph::add_described_owned`](crate::Graph::add_described_owned) added no node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddOwnedError {
    /// The graph refused the owner.
    Owner(OwnerError),
    /// The factory couldn't build the node.
    Build(NodeError),
}

impl fmt::Display for AddOwnedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Owner(error) => error.fmt(f),
            Self::Build(error) => write!(f, "can't build the node: {error}"),
        }
    }
}

impl core::error::Error for AddOwnedError {}
