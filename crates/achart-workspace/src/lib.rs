//! Workspace format of AChartEngine: what goes in a workspace's `workspace.json` (ADR 0010).
//!
//! A [`Workspace`] holds a graph as [`Graph::save`](achart_core::Graph::save) gives it, the
//! viewport, the panes and the drawings. [`Workspace::to_json`] writes it, and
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
//! Version 2 looks like this:
//!
//! ```json
//! {
//!   "version": 2,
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
//!           "edit": "disconnect",
//!           "input": {
//!             "node": 2,
//!             "port": 0
//!           }
//!         }
//!       ]
//!     ],
//!     "redo": []
//!   },
//!   "viewport": {
//!     "start": 0,
//!     "end": 86400000000000,
//!     "y": "auto"
//!   },
//!   "panes": [
//!     {
//!       "id": 0,
//!       "height": 1.0,
//!       "axes": [
//!         {
//!           "id": 0,
//!           "side": "right",
//!           "y": "auto"
//!         }
//!       ]
//!     }
//!   ],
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
//! - `viewport` and `panes` are `null` in a workspace without a chart, such as a headless run.
//! - `history` is the undo history (ADR 0045): the steps to undo and to redo, the latest last,
//!   each a list of the edits that take it back or make it again. An edit's `edit` member is
//!   `remove` (with `node`), `restore` or `replace` (with a node's members), `restart` (with
//!   `node`, and `nodes` to build again), `connect` (with a connection's members) or
//!   `disconnect` (with `input`). Version 1, the first, is version 2 without `history`, and
//!   opens with an empty history.
//! - A drawing's state is its tool's MessagePack bytes, in hex: the engine has no drawing tools
//!   yet (T6), so it keeps the state without reading it, as it does a node's settings.

#![no_std]

extern crate alloc;

mod json;
mod read;
mod write;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_core::SavedGraph;
use achart_view::{LayoutError, PaneLayout, Viewport, ViewportError};

pub use json::SyntaxError;

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The format version [`Workspace::to_json`] writes. [`Workspace::from_json`] reads this one
/// and every one before it.
pub const FORMAT_VERSION: u64 = 2;

/// Everything `workspace.json` holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// The graph, as [`Graph::save`](achart_core::Graph::save) gives it.
    pub graph: SavedGraph,
    /// Which keys the chart shows. `None` without a chart.
    pub viewport: Option<Viewport>,
    /// The chart's panes and their y-axes. `None` without a chart.
    pub panes: Option<PaneLayout>,
    /// The drawings on the chart, in the order they are drawn.
    pub drawings: Vec<Drawing>,
}

/// A drawing on the chart: the tool that made it and the state the tool saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawing {
    /// The tool's kind, as a node's kind names its plugin or built-in.
    pub tool: String,
    /// The tool's state, as MessagePack. The engine keeps it without reading it.
    pub state: Vec<u8>,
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
    /// The viewport's range is empty.
    Viewport(ViewportError),
    /// The panes break a rule of [`PaneLayout::new`].
    Panes(LayoutError),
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
