//! Workspace format of AChartEngine: what goes in a workspace's `workspace.json` (ADR 0010).
//!
//! A [`Workspace`] holds a graph as [`Graph::save`](achart_core::Graph::save) gives it
//! (drawings included) and the window's [`ChartLayout`]: its charts, each with a viewport and
//! panes. [`Workspace::to_json`] writes it, and
//! [`Workspace::from_json`] reads it back from the current format version or any older one.
//! [`Graph::load`](achart_core::Graph::load) then builds the graph through the host's factory,
//! and reports the nodes whose plugin is missing without failing the rest.
//!
//! This crate only turns a workspace into text and back. Where workspaces live, and writing the
//! text to a temporary file and renaming it over the old one, is the host's job (ADR 0035).
//!
//! It is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).
//!
//! # Format
//!
//! Version 4 looks like this:
//!
//! ```json
//! {
//!   "version": 4,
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
//!   "layout": {
//!     "split": 1,
//!     "direction": "left-to-right",
//!     "children": [
//!       {
//!         "share": 2.0,
//!         "node": {
//!           "chart": 0,
//!           "viewport": {
//!             "start": 0,
//!             "end": 86400000000000,
//!             "y": "auto"
//!           },
//!           "panes": [
//!             {
//!               "id": 0,
//!               "height": 1.0,
//!               "axes": [
//!                 {
//!                   "id": 1,
//!                   "side": "right",
//!                   "y": "auto"
//!                 }
//!               ]
//!             }
//!           ],
//!           "link": 1,
//!           "symbol": "BTC-USD"
//!         }
//!       },
//!       {
//!         "share": 1.0,
//!         "node": {
//!           "chart": 2,
//!           "viewport": {
//!             "start": 0,
//!             "end": 604800000000000,
//!             "y": "auto"
//!           },
//!           "panes": [
//!             {
//!               "id": 0,
//!               "height": 1.0,
//!               "axes": [
//!                 {
//!                   "id": 1,
//!                   "side": "right",
//!                   "y": "auto"
//!                 }
//!               ]
//!             }
//!           ],
//!           "link": 1,
//!           "symbol": "BTC-USD"
//!         }
//!       }
//!     ]
//!   },
//!   "drawings": [
//!     {
//!       "tool": "trendline",
//!       "state": "92cd03e8cd07d0"
//!     }
//!   ]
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
//! - `layout` is the window's [`ChartLayout`] (ADR 0051): a chart, with `chart` its id, or a
//!   split, with `split` its id, its `direction` (`"left-to-right"` or `"top-to-bottom"`) and its
//!   `children`, each a `share` and a `node`. A chart has its viewport and panes, its `link`
//!   group and its `symbol`, either `null` when it has none. `layout` is `null` in a workspace
//!   without a chart, such as a headless run. Version 3 has a top-level `viewport` and `panes`
//!   for its one chart in place of `layout`, and differs from version 4 in nothing else. A
//!   version 1 to 3 file opens as a layout of that chart with id 0, the default panes if `panes`
//!   is `null` and no link group or symbol, or with no layout if `viewport` is `null`.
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

use alloc::string::String;
use core::fmt;

use achart_core::SavedGraph;
use achart_view::{ChartLayout, ChartLayoutError, LayoutError, ViewportError};

pub use json::SyntaxError;

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The format version [`Workspace::to_json`] writes. [`Workspace::from_json`] reads this one
/// and every one before it.
pub const FORMAT_VERSION: u64 = 4;

/// Everything `workspace.json` holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// The graph, as [`Graph::save`](achart_core::Graph::save) gives it, with its drawings.
    pub graph: SavedGraph,
    /// The window's charts, with their viewports, panes and link groups. `None` without a
    /// chart.
    pub layout: Option<ChartLayout>,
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
        }
    }
}

impl core::error::Error for ReadError {}

impl Workspace {
    /// Writes the workspace as `workspace.json` text, in format version [`FORMAT_VERSION`].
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
