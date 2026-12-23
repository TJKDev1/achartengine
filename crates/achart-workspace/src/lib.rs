//! Workspace format of AChartEngine: what goes in a workspace's `workspace.json` (ADR 0010).
//!
//! A [`Workspace`] holds a graph as [`Graph::save`](achart_core::Graph::save) gives it, with
//! its drawings, windows, charts, owners, series, settings layers and undo history, and the
//! app's windows, each a [`ChartLayout`] of charts with their viewports and panes; a window's key
//! and its charts' ids are the graph's (ADR 0066). The windows' and charts' theme layers are
//! settings layers of the graph ([`ThemeScope`]). [`Workspace::to_json`] writes it, and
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
//! Version 10 looks like this, shortened; `fixtures/version-10.json` has every member and every
//! kind of edit:
//!
//! ```json
//! {
//!   "version": 10,
//!   "stores": "plugins",
//!   "seed": 7,
//!   "nodes": [
//!     {
//!       "id": 0,
//!       "kind": "achart.sma",
//!       "settings_version": 2,
//!       "settings": {
//!         "period": 20
//!       },
//!       "owner": {
//!         "chart": 0
//!       }
//!     }
//!   ],
//!   "connections": [],
//!   "drawings": [],
//!   "windows": [1],
//!   "charts": [
//!     {
//!       "chart": 0,
//!       "window": 1,
//!       "symbol": "BTC-USD",
//!       "timeframe": "1h"
//!     }
//!   ],
//!   "series": [
//!     {
//!       "id": 0,
//!       "kind": "chart.line",
//!       "settings_version": 1,
//!       "settings": {},
//!       "inputs": [
//!         {
//!           "node": 0,
//!           "port": 0
//!         }
//!       ],
//!       "placements": [
//!         {
//!           "chart": 0,
//!           "pane": 0,
//!           "axis": 1
//!         }
//!       ],
//!       "owner": {
//!         "chart": 0
//!       }
//!     }
//!   ],
//!   "layers": [
//!     {
//!       "key": "10:achart.sma,5:chart,1:0,3:all,",
//!       "scope": {
//!         "chart": 0
//!       },
//!       "settings_version": 2,
//!       "values": {
//!         "period": 20
//!       }
//!     }
//!   ],
//!   "history": {
//!     "undo": [
//!       [
//!         {
//!           "edit": "remove-layer",
//!           "key": "10:achart.sma,5:chart,1:0,3:all,"
//!         },
//!         {
//!           "edit": "app",
//!           "apply": "01",
//!           "take_back": "02"
//!         }
//!       ]
//!     ],
//!     "redo": []
//!   },
//!   "layouts": [
//!     {
//!       "window": 1,
//!       "layout": {
//!         "chart": 0,
//!         "viewport": null,
//!         "panes": [
//!           {
//!             "id": 0,
//!             "height": 1.0,
//!             "axes": [
//!               {
//!                 "id": 1,
//!                 "side": "right",
//!                 "y": "auto"
//!               }
//!             ]
//!           }
//!         ],
//!         "link": null
//!       }
//!     }
//!   ],
//!   "shells": {}
//! }
//! ```
//!
//! - A node has its `settings_version`, the version of its plugin's settings schema its
//!   settings were resolved for (ADR 0062), and an `owner` if it has one, `{"chart": id}`,
//!   `{"window": id}` or `{"node": id}`. Its settings are the MessagePack map of `achart-abi`'s
//!   `Settings`, written as a JSON object so people can read and edit them. An integer is
//!   written without a decimal point and an `f64` always with one or an exponent, so each reads
//!   back as the type it was. A NaN or infinite `f64` is written `{"f64": "NaN"}`, `"inf"` or `"-inf"`. Settings
//!   in another encoding are kept byte for byte as `settings_msgpack`, in hex. Versions 1 to 5
//!   have no settings version, and read each description at version 1.
//! - `windows` are the ids of the graph's windows, `charts` its charts with the window each is
//!   in, its symbol and its timeframe, which the engine doesn't read (ADR 0062). The graph's
//!   window, chart and series ids, wherever they appear (owners, scopes, placements and the
//!   history's edits included), are below 2^53, which every JSON reader keeps exactly.
//! - `series` are the graph's series in the order the panes draw them (ADR 0065), each with its
//!   `id`, `kind` and settings as a node has them, the outputs it reads in `inputs`, its
//!   `placements`, each a chart, a pane and an axis, and an `owner` if it has one. A series of a
//!   kind the app doesn't have is kept.
//!   Version 8 requires `settings_version` on each series, including those in `add-series` and
//!   `set-series` edits. It is the schema version used to resolve the settings, or `null`
//!   when unknown. Versions 6 and 7 read it as unknown even if the member is present.
//! - `layers` are the graph's settings layers in the order of their keys, each with its `key`,
//!   or `key_hex` for a key that isn't UTF-8, its `scope`, `"workspace"` or `{"chart": id}`,
//!   `{"window": id}`, `{"node": id}` or `{"series": id}`, its `settings_version`, and its
//!   `values` as a node has its settings, or `values_msgpack`. The engine keeps a layer it can't
//!   read. `achart-desktop` makes its keys as ADR 0062 sets out.
//! - Timestamps are integers of nanoseconds, and a fixed y range is
//!   `{"fixed": {"start": 0.0, "end": 1.0}}`. An axis on a log scale has `"scale": "log"`; a
//!   linear axis leaves `scale` out, and a read takes a missing `scale` or `"linear"` as linear.
//!   Only version 6 files have it, though every version's reader accepts it.
//! - An axis with margins has `"margins": {"top": 0.8, "bottom": 0.0}`, shares of its pane's height
//!   ([`AxisMargins`](achart_view::AxisMargins), #838), with both members. An axis without
//!   margins omits it. It joined version 8 without a bump, as ADR 0066 allows an optional member
//!   before the first release: an older engine reads past it and spreads the axis over its whole
//!   pane.
//! - `layouts` are the app's windows (ADR 0066), each with its key in `window` and its
//!   [`ChartLayout`] in `layout` (ADR 0051): a chart, with `chart` its id, or a split, with
//!   `split` its id, its `direction` (`"left-to-right"` or `"top-to-bottom"`) and its
//!   `children`, each a `share` and a `node`. A chart has its viewport and panes and its `link`
//!   group, `null` when it has none. A `null` viewport shows every row, with new rows coming
//!   into view. `{"bar_width", "room"}` shows the newest rows at that width, and
//!   `{"start", "end", "y"}` shows that range. An object that fits neither shows every row and is
//!   listed in [`ReadWorkspace::warnings`] instead of failing the file (#369). `layouts`
//!   is empty in a workspace without a chart, such as a headless run. They
//!   are written in the order of their keys and read in any order. Each key is below 2^53,
//!   names one window and is the id of the graph's window, and each chart id is the graph's chart
//!   in that window, whose symbol and timeframe are in `charts` ([`check_workspace`]). A graph's
//!   chart needn't be in a layout.
//! - A layout may also carry the window's frame ([`WindowFrame`], #334): `size`
//!   (`{"width": w, "height": h}`, logical pixels, each at least 1), `position`
//!   (`{"x": x, "y": y}`, physical pixels of the virtual screen, each an `i32`), and
//!   `"maximized": true` and `"full_screen": true`. Each is written only when known or set. A
//!   missing member reads as unknown or `false`, and so does one that doesn't fit, which is
//!   listed in [`ReadWorkspace::warnings`] instead of failing the file.
//!
//!   These joined version 7 without a bump, as ADR 0066 allows an optional member before the
//!   first release. An older engine reads past them and opens the window where the system puts
//!   it.
//! - A window's panels are the nodes the graph's owners put in it, so version 6 writes none
//!   and reads past a `panels` member: a read gives each window those nodes, in order of id
//!   ([`check_workspace`]). A window of panels alone has a `null` layout, and a window has a
//!   chart or a panel. Version 5 lists each window's node ids in `panels`. Reading version 5
//!   turns its panels into owners and adds each window that has one to the graph's windows
//!   under its key. It drops a panel whose node isn't saved, then a window left with nothing,
//!   and a save writes the current version (ADR 0066).
//! - A window's and a chart's theme layers (ADR 0060) are settings layers of the graph, with the
//!   plugin id [`THEME_PLUGIN`], the window's or the chart's scope and the variant `all`, as
//!   [`ThemeScope::key`] makes the key, at settings version [`THEME_LAYER_VERSION`]. Their
//!   values are one string for each token, its name after the part `values/` for both modes or
//!   `light/` or `dark/` for one, such as `"dark/color.up": "#000000"`, holding the value as a
//!   theme file writes it in quotes ([`SavedTheme`]). Removing the window or the chart takes its
//!   layer, and an undo brings it back. A layer's values take at most
//!   [`MAX_THEME_LAYER_BYTES`], 64 KiB.
//! - Before #458, versions 5 to 7 kept them as an optional `theme` member of a window, or of a
//!   chart in its layout, with `values`, `light` and `dark` objects of those strings. The writer
//!   no longer writes one. A read turns each that sets something into its layer, keyed by the
//!   graph's ids once a version 5 or 6 file's charts have them, unless the graph has a layer
//!   under that key: the layer wins. A member whose layer would take more than 64 KiB is refused.
//!   The saved history from before #458 never removed those layers, so a read puts the removal
//!   of each layer it adds into the step that removes its window or chart, right before that
//!   removal, as a live graph records a close; otherwise the undo or redo of that step would
//!   fail. This needs no new version: an engine from before #458 that
//!   opens a newer file keeps its theme layers and saves them again, though it doesn't draw them
//!   (ADR 0066).
//! - `shells` holds each shell's state in hex by the shell's id (#309). Nothing in the engine
//!   fills it yet: a read keeps what it holds for the next write, and a missing one is empty.
//! - Versions 5 and 6 number each layout's charts themselves, and a chart of a layout has a
//!   `symbol`, a string or `null`. Reading one makes each window the graph's: a layout whose
//!   key names a graph window becomes its layout, and one whose key names none adds a graph
//!   window under that key. A layout whose graph window has exactly as many charts as it takes
//!   them, the graph's in order of id as the layout's in reading order. Every other layout's
//!   charts get new ids in the graph, counting up from one above every chart the graph has or
//!   its history names, in the order of the keys and of each layout's charts, and the graph gets
//!   a chart of each id in the window, with the layout chart's symbol and no timeframe. A chart's
//!   `theme` member follows its chart's id. A version 6 graph chart that didn't pair up stays
//!   where it was, and no layout shows it ([`Workspace::unshown_charts`], ADR 0066).
//! - Version 5 has the app's windows in `windows`, with their `panels`, and none of the
//!   graph's windows, charts, series or layers. Version 4 has one `layout` in place of
//!   `windows`, `null` without a chart, and its charts always have a viewport. It opens as one
//!   window with key 0, or none. Version 3 has a top-level `viewport` and `panes` for its one
//!   chart in place of `layout`, and differs from version 4 in nothing else. A version 1 to 3
//!   file opens as one window with key 0 holding a layout of that chart, the default panes if
//!   `panes` is `null` and no link group or symbol, or with no window if `viewport` is `null`;
//!   versions 1 to 4 convert as version 5 does.
//! - A connection over a feedback edge has an `"edge": "feedback"` member, and one without an
//!   `edge` is a forward edge (ADR 0042). That member is all version 2 adds to version 1, whose
//!   connections are all forward edges.
//! - `drawings` are the graph's drawings in the order they are drawn (ADR 0038). A drawing's
//!   state is its tool's MessagePack bytes, in hex, which the engine keeps without reading, as
//!   it does a node's settings. A drawing's id isn't written: a load numbers the drawings again.
//!   From version 7 on a drawing has a `placement` (#421): its `chart`, below 2^53, its `pane`
//!   and its `axis`, which is left out for the pane's main axis. A drawing in the history's
//!   `add-drawing` has one too.
//! - A file has a placement on every drawing or on none, in the history too: a read refuses one
//!   with some of each. Versions 1 to 6, and version 7 files written before #421, have none,
//!   and a read places every drawing on the first chart, in reading order, of the layout with
//!   the lowest key, on that chart's top pane and the pane's main axis; a file without a layout
//!   gets a window of one chart with the default panes for them, numbered after every window
//!   and chart the graph has or its history names. Before #421 removing a chart left its
//!   drawings, so a read puts a `remove-drawing` of each drawing on the chart right before each
//!   `remove-chart` of it in the steps to redo, as a live graph records a close. The steps to
//!   undo are left as they are: a load cuts the step that removes the chart while drawings are
//!   on it, with the steps older than it, and says so. A step that doesn't fit for another
//!   reason, such as one that puts a drawing back while its chart is gone, is cut the same
//!   way.
//! - `history` is the undo history (ADR 0045): the steps to undo and to redo, the latest last,
//!   each a list of the edits that take it back or make it again. An edit's `edit` member is
//!   `remove` (with `node`), `restore` or `replace` (with a node's members), `restart` (with
//!   `node`, and `nodes` to build again), `connect` (with a connection's members, `edge`
//!   included), `disconnect` (with `input`), `add-drawing` (with `id` and a drawing's members),
//!   `set-drawing` (with `id` and `state`) or `remove-drawing` (with `id`). A drawing's `id` is
//!   the number a load gives it: the drawings in `drawings` are numbered from 0, and one only
//!   the history names comes after them. From version 7 on, `history` may also carry optional
//!   `undo_labels` and `redo_labels` arrays of strings or `null`, one per step, written only
//!   when at least one step has a label (#511). History is all version 3 adds to version 2, and
//!   versions 1 and 2 open with an empty history.
//! - Version 6 adds the edits `add-window` and `remove-window` (with `window`), `add-chart`
//!   and `set-chart` (with a chart's members), `remove-chart` (with `chart`), `set-owner` (with
//!   `node` and `owner`, `null` for none), `set-layer` (with a layer's members), `remove-layer`
//!   (with `key` or `key_hex`), `app` (with `apply` and `take_back` in hex, ADR 0065),
//!   `add-series` (with `at`, its place in the order, and a series' members), `set-series`
//!   (with a series' members), `remove-series` (with `id`) and `move-series` (with `id` and
//!   `to`). An app edit's bytes are the app's: the engine keeps them as they are and can't
//!   renumber ids inside them, so an app puts a version of its own in them. `achart-desktop`'s
//!   windows start theirs with `achart-desktop.layouts.1`, from version 7 on.
//! - Version 7 adds a drawing's `placement` to version 6. A host drops each series' placement
//!   and each drawing on a pane its chart's layout doesn't have, and reports them
//!   ([`Workspace::drop_missing_panes`]).
//! - Version 9 adds `stores` to version 8: the folder beside the file with the plugins' stores,
//!   `"plugins"` or `"stores-<number>"` ([`StoresFolder`], ADR 0096). In versions 1 to 8 it is
//!   always `plugins`. An older engine would look there and find other stores or none, so the
//!   format version goes up and it refuses the file.
//! - Version 10 lets a node own a node (ADR 0098): a node's `owner`, and that of a `set-owner` in
//!   the history, may be `{"node": id}`, the id of a node that no node owns. An older engine would
//!   call the file damaged, so the format version goes up and it says the file is newer.

#![no_std]

extern crate alloc;

mod read;
pub mod share;
mod stores;
mod theme;
pub mod toml;
mod write;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_core::{DroppedDrawing, Missing, NodeId, Owner, SavedGraph, Unplaced, WindowId};
use achart_view::{ChartId, ChartLayout, ChartLayoutError, LayoutError, PaneId};

pub use achart_json::SyntaxError;
pub use stores::StoresFolder;
pub use theme::{MAX_THEME_LAYER_BYTES, THEME_LAYER_VERSION, THEME_PLUGIN, ThemeScope};

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The format version [`Workspace::to_json`] writes. [`Workspace::from_json`] reads this one
/// and every one before it.
pub const FORMAT_VERSION: u64 = 10;

/// Everything `workspace.json` holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// The graph, as [`Graph::save`](achart_core::Graph::save) gives it, with its drawings.
    pub graph: SavedGraph,
    /// The app's windows, each with its charts and panels. Empty without a window, as in a
    /// headless run. [`check_workspace`] gives the rules they keep with the graph, which
    /// reading keeps and `achart-desktop` checks before it writes.
    pub windows: Vec<SavedWindow>,
    /// Each shell's state, by the shell's id, in the bytes the shell gave (#309). Nothing in
    /// the engine writes one yet, and a load keeps those it reads.
    pub shells: BTreeMap<String, Vec<u8>>,
    /// The folder with the plugins' stores. The host that writes the file picks it.
    pub stores: StoresFolder,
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
    /// The node ids of the panels in the window, in order of id: the nodes the graph's owners
    /// put in it. Version 6 doesn't write them, since the owners hold them; a read fills them
    /// from the owners, and [`Workspace::take_panels_from_owners`] does the same before a save.
    /// Nothing in the engine opens a panel yet (#309).
    pub panels: Vec<NodeId>,
    /// Where the window was on screen and how large, so it opens there again (#334).
    pub frame: WindowFrame,
}

impl SavedWindow {
    /// A window with key `key`, the charts of `layout` and the panels `panels`, and no saved
    /// [`frame`](Self::frame).
    #[must_use]
    pub const fn new(key: u64, layout: Option<ChartLayout>, panels: Vec<NodeId>) -> Self {
        Self {
            key,
            layout,
            panels,
            frame: WindowFrame::NONE,
        }
    }
}

/// Where a window was on screen, how large it was, and whether it filled its monitor (#334).
///
/// The size is in logical pixels, so the window looks as large after its monitor's scale
/// changes, or on another monitor, since drawing and input are logical too (#358). The position
/// is in physical pixels of the system's virtual screen, the space monitor bounds are given in,
/// so a host can tell whether it is still on an attached monitor. Either is `None` when the host
/// didn't know it, as on Wayland, which gives no window its position; the window then opens
/// where the system puts it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowFrame {
    /// The size inside the window's border and title bar, in logical pixels.
    pub size: Option<FrameSize>,
    /// The top-left corner of the window's border, in physical pixels of the virtual screen.
    pub position: Option<FramePosition>,
    /// Whether the window was maximized. `size` and `position` are then those it had before,
    /// which it gets back when the user restores it.
    pub maximized: bool,
    /// Whether the window filled its monitor with no border. `size` and `position` are then
    /// those it had before, as for `maximized`.
    pub full_screen: bool,
}

impl WindowFrame {
    /// A frame that says nothing, so the window opens where and as large as the system picks.
    pub const NONE: Self = Self {
        size: None,
        position: None,
        maximized: false,
        full_screen: false,
    };
}

/// A window's size in logical pixels, at least 1 by 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSize {
    /// The width inside the border, in logical pixels.
    pub width: u32,
    /// The height inside the border and title bar, in logical pixels.
    pub height: u32,
}

/// The top-left corner of a window's border in physical pixels of the virtual screen, which is
/// negative on a monitor to the left of or above the primary one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePosition {
    /// Pixels from the primary monitor's left edge.
    pub x: i32,
    /// Pixels from the primary monitor's top edge.
    pub y: i32,
}

/// A window's or a chart's theme layer: each token's name and its value as a theme file writes
/// it in quotes, such as `color.up` and `#7ed3bc` (ADR 0060). The graph keeps it as a settings
/// layer under [`ThemeScope::key`], which [`SavedTheme::layer`] makes and
/// [`SavedTheme::from_layer`] reads (ADR 0066).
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
    /// The panels of the window with this key aren't the nodes the graph's owners put in it,
    /// in order of id ([`check_workspace`]).
    PanelsNotOwned(u64),
    /// The graph has no window with this key, which a layout's key must name
    /// ([`check_workspace`]).
    NoGraphWindow(u64),
    /// A layout names a chart the graph doesn't have in the layout's window
    /// ([`check_workspace`]).
    ChartNotInWindow {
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
            Self::PanelsNotOwned(key) => write!(
                f,
                "the panels of window {key} aren't the nodes the graph's owners put in it"
            ),
            Self::NoGraphWindow(key) => {
                write!(
                    f,
                    "window {key} has a layout, and the graph has no such window"
                )
            }
            Self::ChartNotInWindow { window, chart } => write!(
                f,
                "window {window}'s layout has chart {}, which the graph doesn't have in it",
                chart.0
            ),
        }
    }
}

impl core::error::Error for WindowsError {}

/// Checks the rules `workspace.json` keeps for its windows: each key is below
/// [`MAX_WINDOW_KEY`] and used once, each window has a chart or a panel, and no node is a panel
/// twice.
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
    }
    Ok(())
}

/// Checks the rules `workspace.json` keeps for a whole workspace: those of [`check_windows`],
/// that each window's key names a window of the graph and each chart of its layout is the
/// graph's chart in that window, and that each window's panels are the nodes the graph's
/// owners put in it, in order of id. The format writes no panels: a read gives each window the
/// nodes its owners put in it (ADR 0066), so panels that differ wouldn't read back.
///
/// A graph's chart needn't be in a layout, as in a headless run.
///
/// # Errors
///
/// The first rule broken, as a [`WindowsError`].
pub fn check_workspace(workspace: &Workspace) -> Result<(), WindowsError> {
    check_windows(&workspace.windows)?;
    let graph = &workspace.graph;
    for window in &workspace.windows {
        let key = window.key;
        if !graph.windows.contains(&WindowId(key)) {
            return Err(WindowsError::NoGraphWindow(key));
        }
        let charts = window.layout.iter().flat_map(ChartLayout::charts);
        for (chart, _) in charts {
            let in_window = graph
                .charts
                .get(&chart)
                .is_some_and(|state| state.window == WindowId(key));
            if !in_window {
                return Err(WindowsError::ChartNotInWindow { window: key, chart });
            }
        }
        if window.panels != panels_of(graph, key) {
            return Err(WindowsError::PanelsNotOwned(key));
        }
    }
    Ok(())
}

/// The nodes of `graph` owned by the window with key `key`, in order of id: the window's
/// panels (ADR 0062).
pub(crate) fn panels_of(graph: &SavedGraph, key: u64) -> Vec<NodeId> {
    let window = Owner::Window(WindowId(key));
    graph
        .owners
        .iter()
        .filter(|&(_, &owner)| owner == window)
        .map(|(&node, _)| node)
        .collect()
}

/// A workspace [`Workspace::from_json`] read, with any warnings about parts it read as defaults
/// instead of failing the file.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadWorkspace {
    /// The workspace.
    pub workspace: Workspace,
    /// Parts of `workspace.json` that didn't fit and were read as defaults, in the order of
    /// [`Workspace::windows`] and each layout's charts.
    pub warnings: Vec<ReadWarning>,
}

/// Something in `workspace.json` that didn't fit, which [`Workspace::from_json`] read as a
/// default instead of failing the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadWarning {
    /// A chart's viewport didn't fit, so the chart reads with no viewport (showing every row)
    /// (#369).
    Viewport {
        /// The window the chart is in.
        window: WindowId,
        /// The chart, under its id in the graph.
        chart: ChartId,
        /// Where the bad value is in `workspace.json`, such as `layouts[0].layout.viewport` or
        /// `layouts[0].layout.viewport.start`.
        path: String,
        /// Why the viewport didn't fit.
        reason: ViewportProblem,
    },
    /// A member of a window's frame didn't fit, so it reads as unknown, or `false` for
    /// `maximized` and `full_screen` (#334).
    Frame {
        /// The window.
        window: WindowId,
        /// Where the bad member is in `workspace.json`, such as `layouts[0].size`.
        path: String,
    },
}

impl fmt::Display for ReadWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Viewport {
                window,
                chart,
                path,
                reason,
            } => match reason {
                ViewportProblem::EmptyRange => write!(
                    f,
                    "{chart} in {window} ({path}): {reason}; showing every row"
                ),
                ViewportProblem::Field { .. } => {
                    write!(f, "{chart} in {window}: {path} {reason}; showing every row")
                }
            },
            Self::Frame { window, path } => write!(
                f,
                "{window}: {path} isn't a size, a position or a flag this engine reads; leaving \
                 it to the system"
            ),
        }
    }
}

/// Why a chart's viewport in `workspace.json` didn't fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewportProblem {
    /// The range's end isn't after its start.
    EmptyRange,
    /// A member of the viewport is missing or isn't what the format puts there.
    Field {
        /// What should be there.
        expected: &'static str,
    },
}

impl fmt::Display for ViewportProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyRange => write!(f, "the viewport's end must be after its start"),
            Self::Field { expected } => write!(f, "must be {expected}"),
        }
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
    /// It doesn't check the workspace: text from one that breaks a rule of
    /// [`check_workspace`] won't read back.
    #[must_use]
    pub fn to_json(&self) -> String {
        achart_json::write(&write::workspace(self))
    }

    /// Reads a workspace from `workspace.json` text of any format version up to
    /// [`FORMAT_VERSION`], converting an older one as the format's docs say: each of its windows
    /// becomes the graph's, and each of its layouts' charts gets a new id in the graph
    /// (ADR 0066).
    ///
    /// A chart whose viewport object doesn't fit shows every row and is listed in
    /// [`ReadWorkspace::warnings`] instead of failing the file (#369).
    ///
    /// # Errors
    ///
    /// A [`ReadError`] if the text isn't JSON, its version is unknown, a value is missing or out
    /// of place, or the windows break a rule of [`check_workspace`].
    pub fn from_json(text: &str) -> Result<ReadWorkspace, ReadError> {
        Self::from_json_with_version(text).map(|(_, read)| read)
    }

    /// Reads a workspace and returns the file's original format version alongside it.
    ///
    /// A host needs the version to tell a file from before settings layers (versions 1 to 5)
    /// from a newer file whose graph has no layers.
    ///
    /// # Errors
    ///
    /// As for [`Self::from_json`].
    pub fn from_json_with_version(text: &str) -> Result<(u64, ReadWorkspace), ReadError> {
        read::workspace(&achart_json::parse(text).map_err(ReadError::Syntax)?)
    }

    /// Gives each window the nodes the graph's owners put in it as its panels, in order of id,
    /// and drops a window left with neither a chart nor a panel, which would show nothing
    /// (ADR 0062 closes such a window). Owners are the one record of which window a panel is in
    /// (ADR 0066), so a host that saves windows it opened from a workspace calls this to bring
    /// their panels up to date with the graph's edits since.
    pub fn take_panels_from_owners(&mut self) {
        for window in &mut self.windows {
            window.panels = panels_of(&self.graph, window.key);
        }
        self.windows
            .retain(|window| window.layout.is_some() || !window.panels.is_empty());
    }

    /// The graph's charts that no window's layout has, in order of id: those a version 6 file
    /// kept beside layouts of their own that didn't pair up with them (ADR 0066), and those of a
    /// headless run. A host reports them, since no window shows them.
    #[must_use]
    pub fn unshown_charts(&self) -> Vec<ChartId> {
        let shown: BTreeSet<ChartId> = self
            .windows
            .iter()
            .filter_map(|window| window.layout.as_ref())
            .flat_map(|layout| layout.charts().into_iter().map(|(id, _)| id))
            .collect();
        self.graph
            .charts
            .keys()
            .copied()
            .filter(|id| !shown.contains(id))
            .collect()
    }

    /// Drops each series' placement and each drawing on a pane that its chart's layout doesn't
    /// have, and returns them with [`Missing::Pane`]: the placements in the order of the series
    /// and of each series' placements, and the drawings in drawing order. A host calls it before
    /// it loads the graph, whose load drops the placements and the drawings on a chart that is
    /// gone (ADR 0065, ADR 0066, #421). A chart in no layout, as in a headless run, keeps its
    /// placements and its drawings, since nothing says which panes it has.
    ///
    /// The drawings go as [`SavedGraph::take_drawings`] takes them, so the history names the
    /// others by their new numbers, and a load drops a history that names one dropped as there.
    pub fn drop_missing_panes(&mut self) -> MissingPanes {
        let panes: BTreeMap<ChartId, BTreeSet<_>> = self
            .windows
            .iter()
            .filter_map(|window| window.layout.as_ref())
            .flat_map(ChartLayout::charts)
            .map(|(id, chart)| (id, chart.panes.panes().iter().map(|pane| pane.id).collect()))
            .collect();
        let gone = |chart: ChartId, pane: PaneId| {
            panes
                .get(&chart)
                .is_some_and(|panes: &BTreeSet<PaneId>| !panes.contains(&pane))
        };
        let mut placements = Vec::new();
        for saved in &mut self.graph.series {
            let series = saved.id;
            saved.series.placements.retain(|&placement| {
                let gone = gone(placement.chart, placement.pane);
                if gone {
                    placements.push(Unplaced {
                        series,
                        placement,
                        missing: Missing::Pane,
                    });
                }
                !gone
            });
        }
        let drawings = self
            .graph
            .take_drawings(|drawing| gone(drawing.placement.chart, drawing.placement.pane))
            .into_iter()
            .map(|drawing| DroppedDrawing {
                drawing,
                missing: Missing::Pane,
            })
            .collect();
        MissingPanes {
            placements,
            drawings,
        }
    }
}

/// What [`Workspace::drop_missing_panes`] dropped because its pane is gone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MissingPanes {
    /// The series' placements, in the order of the series and of each series' placements.
    pub placements: Vec<Unplaced>,
    /// The drawings, in drawing order.
    pub drawings: Vec<DroppedDrawing>,
}

/// `layout` as `workspace.json` writes a window's `layout`, for an app that keeps layouts in
/// bytes of its own, such as the app edits of `achart-desktop`'s windows (ADR 0065).
#[must_use]
pub fn layout_to_json(layout: &ChartLayout) -> String {
    achart_json::write(&write::layout_node(layout.root()))
}

/// Reads a layout that [`layout_to_json`] wrote. A chart's viewport object that doesn't fit
/// reads as `None` (showing every row).
///
/// # Errors
///
/// A [`ReadError`] if the text isn't JSON, a value is missing or out of place, or the layout
/// breaks a rule of [`ChartLayout::new`].
pub fn layout_from_json(text: &str) -> Result<ChartLayout, ReadError> {
    read::layout(&achart_json::parse(text).map_err(ReadError::Syntax)?)
}

#[cfg(test)]
mod tests;
