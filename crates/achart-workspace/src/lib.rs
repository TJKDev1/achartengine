//! Workspace format of AChartEngine: what goes in a workspace's `workspace.json` (ADR 0010).
//!
//! A [`Workspace`] holds a graph as [`Graph::save`](achart_core::Graph::save) gives it
//! (drawings included) and the app's windows, each a [`ChartLayout`] of charts with their
//! viewports and panes, and the theme layers of the windows and charts that have one.
//! [`Workspace::to_json`] writes it, and [`Workspace::from_json`] reads it back from the current
//! format version or any older one. [`Graph::load`](achart_core::Graph::load) then builds the
//! graph through the host's factory, and reports the nodes whose plugin is missing without failing
//! the rest.
//!
//! This crate only turns a workspace into text and back. Where workspaces live, and writing the
//! text to a temporary file and renaming it over the old one, is the host's job (ADR 0035).
//!
//! It is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).
//!
//! # Format
//!
//! Version 5 looks like this:
//!
//! ```json
//! {
//!   "version": 5,
//!   "seed": 7,
//!   "nodes": [
//!     {
//!       "id": 0,
//!       "kind": "random-walk",
//!       "settings": {
//!         "start": 100.0
//!       }
//!     },
//!     {
//!       "id": 2,
//!       "kind": "sma",
//!       "settings": {
//!         "column": "close",
//!         "period": 20
//!       }
//!     }
//!   ],
//!   "connections": [
//!     {
//!       "from": {
//!         "node": 0,
//!         "port": 0
//!       },
//!       "to": {
//!         "node": 2,
//!         "port": 0
//!       }
//!     }
//!   ],
//!   "history": {
//!     "undo": [
//!       [
//!         {
//!           "edit": "restore",
//!           "id": 1,
//!           "kind": "sma",
//!           "settings": {
//!             "column": "close",
//!             "period": 10
//!           }
//!         }
//!       ],
//!       [
//!         {
//!           "edit": "set-drawing",
//!           "id": 0,
//!           "state": "92cd03e8cd07d0"
//!         }
//!       ]
//!     ],
//!     "redo": []
//!   },
//!   "windows": [
//!     {
//!       "window": 0,
//!       "layout": {
//!         "split": 1,
//!         "direction": "left-to-right",
//!         "children": [
//!           {
//!             "share": 2.0,
//!             "node": {
//!               "chart": 0,
//!               "viewport": {
//!                 "start": 0,
//!                 "end": 86400000000000,
//!                 "y": "auto"
//!               },
//!               "panes": [
//!                 {
//!                   "id": 0,
//!                   "height": 1.0,
//!                   "axes": [
//!                     {
//!                       "id": 1,
//!                       "side": "right",
//!                       "y": "auto"
//!                     }
//!                   ]
//!                 }
//!               ],
//!               "link": 1,
//!               "symbol": "BTC-USD",
//!               "theme": {
//!                 "values": {
//!                   "knob.weight": "2"
//!                 },
//!                 "dark": {
//!                   "color.up": "#7ed3bc"
//!                 }
//!               }
//!             }
//!           },
//!           {
//!             "share": 1.0,
//!             "node": {
//!               "chart": 2,
//!               "viewport": null,
//!               "panes": [
//!                 {
//!                   "id": 0,
//!                   "height": 1.0,
//!                   "axes": [
//!                     {
//!                       "id": 1,
//!                       "side": "right",
//!                       "y": "auto"
//!                     }
//!                   ]
//!                 }
//!               ],
//!               "link": 1,
//!               "symbol": "BTC-USD"
//!             }
//!           }
//!         ]
//!       },
//!       "panels": []
//!     }
//!   ],
//!   "drawings": [
//!     {
//!       "tool": "trendline",
//!       "state": "92cd03e8cd07d0"
//!     }
//!   ],
//!   "shells": {}
//! }
//! ```
//!
//! - A node's settings are the MessagePack map of `achart-abi`'s `Settings`, written as a JSON
//!   object so people can read and edit them. An integer is written without a decimal point
//!   and an `f64` always with one or an exponent, so each reads back as the type it was. A NaN
//!   or infinite `f64` is written `{"f64": "NaN"}`, `"inf"` or `"-inf"`. Settings in another
//!   encoding are kept byte for byte as `settings_msgpack`, in hex.
//! - Timestamps are integers of nanoseconds, and a fixed y range is
//!   `{"fixed": {"start": 0.0, "end": 1.0}}`.
//! - `windows` are the app's windows (ADR 0066), each with its key in `window` and its
//!   [`ChartLayout`] in `layout` (ADR 0051): a chart, with `chart` its id, or a split, with
//!   `split` its id, its `direction` (`"left-to-right"` or `"top-to-bottom"`) and its
//!   `children`, each a `share` and a `node`. A chart has its viewport and panes, its `link`
//!   group and its `symbol`, the last two `null` when it has none. A `null` viewport shows every
//!   row, with new rows coming into view. `windows` is empty in a workspace without a chart,
//!   such as a headless run. They are written in the order of their keys and read in any
//!   order. Each key is below 2^53 and names one window ([`check_windows`]).
//! - A window or a chart may have a `theme`: the values its theme layer sets (ADR 0060), as a
//!   `values` object for both modes and `light` and `dark` objects for one, each from a token's
//!   name to its value as a theme file writes it in quotes. A missing `theme`, or a missing
//!   object in it, sets nothing, and neither is written empty. The names and values are kept as
//!   strings: the host checks them when it builds the theme. `theme` came after version 5 did,
//!   so a file without it is no older; an engine from before reads past it and drops the layers.
//!   Version 6 moves the layers into the graph's settings layers (#296, ADR 0060).
//! - A window's `panels` are the node ids of its panels, and `shells` holds each shell's state
//!   in hex by the shell's id (#309). Nothing in the engine fills them yet: a read keeps what
//!   they hold for the next write, and a missing one is empty. No node is a panel twice. A
//!   window of panels alone has a `null` layout, and a window has a chart or a panel.
//! - Version 4 has one `layout` in place of `windows`, `null` without a chart, and its charts
//!   always have a viewport. It opens as one window with key 0, or none. Version 3 has a
//!   top-level `viewport` and `panes` for its one chart in place of `layout`, and differs from
//!   version 4 in nothing else. A version 1 to 3 file opens as one window with key 0 holding a
//!   layout of that chart with id 0, the default panes if `panes` is `null` and no link group or
//!   symbol, or with no window if `viewport` is `null`.
//! - A connection over a feedback edge has an `"edge": "feedback"` member, and one without an
//!   `edge` is a forward edge (ADR 0042). That member is all version 2 adds to version 1, whose
//!   connections are all forward edges.
//! - `drawings` are the graph's drawings in the order they are drawn (ADR 0038). A drawing's
//!   state is its tool's MessagePack bytes, in hex, which the engine keeps without reading, as
//!   it does a node's settings. A drawing's id isn't written: a load numbers the drawings again.
//! - `history` is the undo history (ADR 0045): the steps to undo and to redo, the latest last,
//!   each a list of the edits that take it back or make it again. An edit's `edit` member is
//!   `remove` (with `node`), `restore` or `replace` (with a node's members), `restart` (with
//!   `node`, and `nodes` to build again), `connect` (with a connection's members, `edge`
//!   included), `disconnect` (with `input`), `add-drawing` (with `id` and a drawing's members),
//!   `set-drawing` (with `id` and `state`) or `remove-drawing` (with `id`). A drawing's `id` is
//!   the number a load gives it: the drawings in `drawings` are numbered from 0, and one only
//!   the history names comes after them. History is all version 3 adds to version 2, and
//!   versions 1 and 2 open with an empty history.

#![no_std]

extern crate alloc;

mod json;
mod read;
mod write;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_core::{NodeId, SavedEdit, SavedGraph};
use achart_view::{ChartId, ChartLayout, ChartLayoutError, LayoutError, ViewportError};

pub use json::SyntaxError;

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The format version [`Workspace::to_json`] writes. [`Workspace::from_json`] reads this one
/// and every one before it.
pub const FORMAT_VERSION: u64 = 5;

/// Everything `workspace.json` holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// The graph, as [`Graph::save`](achart_core::Graph::save) gives it, with its drawings.
    pub graph: SavedGraph,
    /// The app's windows, each with its charts and panels. Empty without a window, as in a
    /// headless run. [`check_windows`] gives the rules they keep, which reading checks and
    /// `achart-desktop` checks before it writes.
    pub windows: Vec<SavedWindow>,
    /// Each shell's state, by the shell's id, in the bytes the shell gave (#309). Nothing in
    /// the engine writes one yet, and a load keeps those it reads.
    pub shells: BTreeMap<String, Vec<u8>>,
}

/// A window as `workspace.json` keeps it: its key, its charts and its panels.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedWindow {
    /// The key the app named the window by, such as `achart-desktop`'s `WindowKey`, below
    /// [`MAX_WINDOW_KEY`]. A load gives the window the same key, as it gives each node its
    /// saved id.
    pub key: u64,
    /// The window's charts, with their viewports, panes, link groups and symbols, or `None` if
    /// it holds only panels.
    pub layout: Option<ChartLayout>,
    /// The node ids of the panels in the window (#309). Nothing in the engine opens a panel
    /// yet, and a load keeps those it reads.
    pub panels: Vec<NodeId>,
    /// The window's theme layer, which lies under its charts' (ADR 0060).
    pub theme: SavedTheme,
    /// The theme layers of the charts that have one, by chart id. Each id names a chart of
    /// `layout` ([`check_windows`]), and a chart without a layer has no entry.
    pub chart_themes: BTreeMap<ChartId, SavedTheme>,
}

impl SavedWindow {
    /// A window with key `key`, the charts of `layout` and the panels `panels`, and no theme
    /// layers.
    #[must_use]
    pub const fn new(key: u64, layout: Option<ChartLayout>, panels: Vec<NodeId>) -> Self {
        Self {
            key,
            layout,
            panels,
            theme: SavedTheme::new(),
            chart_themes: BTreeMap::new(),
        }
    }
}

/// A theme layer as `workspace.json` keeps it: each token's name and its value as a theme file
/// writes it in quotes, such as `color.up` and `#7ed3bc` (ADR 0060).
///
/// This crate doesn't read theme values, so it keeps them as strings; the host checks them when
/// it builds the theme, and skips a name or a value it can't read as a theme file's reader does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedTheme {
    /// The values for both modes.
    pub values: BTreeMap<String, String>,
    /// The values for light mode, which beat the same name's in `values`.
    pub light: BTreeMap<String, String>,
    /// The values for dark mode, which beat the same name's in `values`.
    pub dark: BTreeMap<String, String>,
}

impl SavedTheme {
    /// A layer that sets nothing.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            values: BTreeMap::new(),
            light: BTreeMap::new(),
            dark: BTreeMap::new(),
        }
    }

    /// Whether the layer sets nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.light.is_empty() && self.dark.is_empty()
    }
}

/// The bound every window key stays below: 2^53, the integers every JSON reader keeps exactly,
/// whatever language it is written in.
pub const MAX_WINDOW_KEY: u64 = 1 << 53;

/// Why windows break a rule of [`check_windows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsError {
    /// Two windows have this key.
    DuplicateWindow(u64),
    /// A window's key isn't below [`MAX_WINDOW_KEY`].
    KeyTooHigh(u64),
    /// A window with this key has neither a chart nor a panel, so it shows nothing.
    EmptyWindow(u64),
    /// This node is listed as a panel twice, in one window or in two.
    DuplicatePanel(NodeId),
    /// The window with this key has a theme layer for a chart its layout doesn't have.
    NoSuchChart {
        /// The window's key.
        window: u64,
        /// The chart.
        chart: ChartId,
    },
}

impl fmt::Display for WindowsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateWindow(key) => write!(f, "two windows have the key {key}"),
            Self::KeyTooHigh(key) => {
                write!(f, "window key {key} isn't below 2^53")
            }
            Self::EmptyWindow(key) => write!(f, "window {key} has neither a chart nor a panel"),
            Self::DuplicatePanel(node) => {
                write!(f, "node {} is listed as a panel twice", node.index())
            }
            Self::NoSuchChart { window, chart } => write!(
                f,
                "window {window} has a theme for chart {}, which it doesn't have",
                chart.0
            ),
        }
    }
}

impl core::error::Error for WindowsError {}

/// Checks the rules `workspace.json` keeps for its windows: each key is below
/// [`MAX_WINDOW_KEY`] and used once, each window has a chart or a panel, no node is a panel
/// twice, and each chart theme is for a chart of its window.
///
/// # Errors
///
/// The first rule broken, as a [`WindowsError`].
pub fn check_windows(windows: &[SavedWindow]) -> Result<(), WindowsError> {
    let mut keys = BTreeSet::new();
    let mut panels = BTreeSet::new();
    for window in windows {
        if window.key >= MAX_WINDOW_KEY {
            return Err(WindowsError::KeyTooHigh(window.key));
        }
        if !keys.insert(window.key) {
            return Err(WindowsError::DuplicateWindow(window.key));
        }
        if window.layout.is_none() && window.panels.is_empty() {
            return Err(WindowsError::EmptyWindow(window.key));
        }
        if let Some(&node) = window.panels.iter().find(|&&node| !panels.insert(node)) {
            return Err(WindowsError::DuplicatePanel(node));
        }
        let has = |chart| {
            window
                .layout
                .as_ref()
                .is_some_and(|layout| layout.chart(chart).is_some())
        };
        if let Some(&chart) = window.chart_themes.keys().find(|&&chart| !has(chart)) {
            return Err(WindowsError::NoSuchChart {
                window: window.key,
                chart,
            });
        }
    }
    Ok(())
}

/// Whether format version [`FORMAT_VERSION`] holds `graph`: it has no windows, charts, node
/// owners, series or settings layers, its undo history names none and holds no app edits, and
/// every description in it and its history is at settings version 1, which a read of version 5
/// gives each. Version 6, the bump of #296 and #315, holds them.
#[must_use]
pub fn fits_format(graph: &SavedGraph) -> bool {
    graph.windows.is_empty()
        && graph.charts.is_empty()
        && graph.owners.is_empty()
        && graph.layers.is_empty()
        && graph.series.is_empty()
        && graph
            .nodes
            .iter()
            .map(|node| &node.description)
            .chain(graph.history.descriptions())
            .all(|description| description.settings_version == 1)
        && graph
            .history
            .undo
            .iter()
            .chain(&graph.history.redo)
            .flatten()
            .all(|edit| !needs_version_6(edit))
}

/// Whether `edit` needs version 6: it edits a chart, a window, a node's owner, a series or a
/// settings layer, or it is an app edit.
fn needs_version_6(edit: &SavedEdit) -> bool {
    match edit {
        SavedEdit::AddWindow { .. }
        | SavedEdit::RemoveWindow { .. }
        | SavedEdit::AddChart { .. }
        | SavedEdit::SetChart { .. }
        | SavedEdit::RemoveChart { .. }
        | SavedEdit::SetOwner { .. }
        | SavedEdit::SetLayer { .. }
        | SavedEdit::RemoveLayer { .. }
        | SavedEdit::App(_)
        | SavedEdit::AddSeries { .. }
        | SavedEdit::SetSeries { .. }
        | SavedEdit::RemoveSeries { .. }
        | SavedEdit::MoveSeries { .. } => true,
        SavedEdit::Remove { .. }
        | SavedEdit::Restore { .. }
        | SavedEdit::Replace { .. }
        | SavedEdit::Restart { .. }
        | SavedEdit::Connect(_)
        | SavedEdit::Disconnect { .. }
        | SavedEdit::AddDrawing { .. }
        | SavedEdit::SetDrawing { .. }
        | SavedEdit::RemoveDrawing { .. } => false,
    }
}

/// Why [`Workspace::from_json`] couldn't read a workspace.
#[derive(Clone, Debug, PartialEq)]
pub enum ReadError {
    /// The text isn't JSON.
    Syntax(SyntaxError),
    /// The format version is 0 or above [`FORMAT_VERSION`], so this engine can't read it.
    UnknownVersion {
        /// The version the file has.
        version: u64,
    },
    /// A value is missing or isn't what the format puts there.
    Field {
        /// Where the value is, such as `nodes[1].settings.period`.
        path: String,
        /// What should be there.
        expected: &'static str,
    },
    /// A viewport's range is empty.
    Viewport(ViewportError),
    /// A chart's panes break a rule of [`PaneLayout::new`](achart_view::PaneLayout::new).
    Panes(LayoutError),
    /// The layout breaks a rule of [`ChartLayout::new`].
    Layout(ChartLayoutError),
    /// The windows break a rule of [`check_windows`].
    Windows(WindowsError),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(error) => write!(f, "workspace.json isn't JSON: {error}"),
            Self::UnknownVersion { version } => write!(
                f,
                "workspace.json has format version {version}, and this engine reads format \
                 versions 1 up to {FORMAT_VERSION}"
            ),
            Self::Field { path, expected } => write!(f, "{path} must be {expected}"),
            Self::Viewport(error) => write!(f, "viewport: {error}"),
            Self::Panes(error) => write!(f, "panes: {error}"),
            Self::Layout(error) => write!(f, "layout: {error}"),
            Self::Windows(error) => write!(f, "windows: {error}"),
        }
    }
}

impl core::error::Error for ReadError {}

impl Workspace {
    /// Writes the workspace as `workspace.json` text, in format version [`FORMAT_VERSION`],
    /// with the windows in the order of their keys.
    ///
    /// It doesn't check the windows or the graph: text from windows that break a rule of
    /// [`check_windows`], or from a graph [`fits_format`] refuses, won't read back. The graph's
    /// windows and charts are left out.
    #[must_use]
    pub fn to_json(&self) -> String {
        json::write(&write::workspace(self))
    }

    /// Reads a workspace from `workspace.json` text of any format version up to
    /// [`FORMAT_VERSION`].
    ///
    /// # Errors
    ///
    /// A [`ReadError`] if the text isn't JSON, its version is unknown, or a value is missing or
    /// out of place.
    pub fn from_json(text: &str) -> Result<Self, ReadError> {
        read::workspace(&json::parse(text).map_err(ReadError::Syntax)?)
    }
}

#[cfg(test)]
mod tests;
