//! Native desktop host of AChartEngine (DESIGN §4.7, ADR 0023, ADR 0053).
//!
//! A [`Host`] holds what an app on the engine runs: the graph, the plugins it loaded on
//! wasmtime, the bus they share, and the real I/O behind `achart-host`'s backends. Today that
//! is [`FileStorage`], which keeps each plugin's store in a file under a folder the app picks.
//! [`Host::step`] wakes the nodes whose calls have results, steps the graph and delivers the
//! bus, in that order. The edits that build nodes from their descriptions, such as
//! [`Host::undo`], go through the host's factory, and [`Host::open_workspace`] and
//! [`Host::save_workspace`] open and save a workspace's folder (ADR 0055).
//!
//! [`run`] opens a window and drives an [`App`] from winit's event loop: on each tick the app
//! wakes its sources and the host steps, the window's input goes through the frontend's
//! [`InputTranslator`](achart_frontend_wgpu::InputTranslator) to the app, and each frame the app
//! builds a draw list that `achart-frontend-wgpu` renders. A [`ChartView`] is the plain chart
//! such an app can show: lines of datasets in the graph, which the user pans, zooms and reads
//! with a crosshair.
//!
//! [`run_windows`] runs a [`MultiWindowApp`] in several windows on the one host, all drawn with
//! one GPU device. [`Windows`] keeps such an app's windows: the charts each lays out, which
//! chart has the keyboard, charts moving between windows, and linked charts following each
//! other's crosshair and symbol across windows through the bus.
//! The user's [`Preferences`] keep the app's settings, each plugin's and their changes to the
//! keybindings in one file. A [`Keymap`] says which of the app's and the plugins' commands a
//! key press runs, and the theme is an app setting the user switches while the app runs
//! (ADR 0056).
//!
//! A [`PluginFolder`] installs plugins from `.wasm` files and keeps what the user approved for
//! each. The trust screens, a [`PermissionPrompt`] and a [`PluginManager`], show the user what
//! a plugin may do and take their answer, drawn with the theme's tokens (ADR 0059).
//!
//! Like the frontend, the crate is native only and stays out of the `wasm32` checks (D1).

mod chart;
mod grants_file;
mod host;
mod install;
mod keymap;
mod settings;
mod storage;
mod theme;
mod trust;
mod window;
mod windows;
mod workspace;

/// A window as a workspace saves it, which [`Windows::saved`] gives and [`Windows::restore`]
/// takes.
pub use achart_workspace::SavedWindow;
pub use achart_workspace::{MAX_WINDOW_KEY, WindowsError, check_windows};
pub use chart::{ChartView, Plot};
pub use grants_file::{Approval, DamagedGrants, MAX_HOST_LEN, valid_host};
pub use host::{FUEL_PER_REQUEST, Host, MEMORY_BYTES};
pub use install::{
    InstallError, InstalledPlugin, Listed, MAX_PLUGIN_BYTES, MAX_VERSION_LEN, PluginFile,
    PluginFolder, Replaces, valid_version,
};
pub use keymap::{
    Binding, BoundBy, CommandRef, KeyOverride, KeyOverrides, Keymap, Owner, chord_from_text,
    chord_text,
};
pub use settings::{DamagedLine, Preferences, PreferencesError, SettingsPage};
pub use storage::FileStorage;
pub use theme::{APPEARANCE, THEME_SETTING, palette};
pub use trust::{
    Choice, Decision, ManagerRequest, ManagerResponse, ManagerRow, ManagerStage, PermissionPrompt,
    PermissionText, PluginManager, PromptItem, PromptStage, Purpose, RowState, Screen, describe,
    describe_host,
};
pub use window::{App, MultiWindowApp, WindowIcon, WindowOptions, run, run_windows, step_time};
pub use windows::{Beside, ChartWindow, Moved, SymbolChanged, WindowError, WindowKey, Windows};
/// The size of a window in pixels, which [`App`] and [`ChartView`] take.
pub use winit::dpi::PhysicalSize;
pub use workspace::{Opened, PLUGINS_FOLDER, WORKSPACE_FILE, WorkspaceError};

use core::fmt;

use achart_core::{NodeError, RunError};
use achart_frontend_wgpu::RendererError;
use achart_host::{InvokeError, PluginError};
use achart_series::SeriesError;
use achart_view::ScaleError;
use winit::error::{EventLoopError, OsError};
use winit::window::BadIcon;

/// Why the host couldn't load a plugin, run the graph or show the window.
#[derive(Debug)]
pub enum DesktopError {
    /// A plugin's module, manifest, settings schema or services didn't load, or the plugin
    /// failed to start.
    Plugin(PluginError),
    /// A node refused its settings or failed to start.
    Node(NodeError),
    /// The plugin has neither the compute nor the sink role, so it can't be a node.
    NotANode(String),
    /// A plugin with this id is loaded already.
    AlreadyLoaded(String),
    /// No plugin with this id is loaded.
    UnknownPlugin(String),
    /// Nodes failed in a step, in the order they ran.
    Step(Vec<RunError>),
    /// A dataset a chart plots lacks its time key or the column the chart draws.
    Series(SeriesError),
    /// A chart's scales couldn't be built for the window.
    Scale(ScaleError),
    /// The renderer couldn't start or draw a frame.
    Renderer(RendererError),
    /// winit's event loop couldn't start or failed.
    EventLoop(EventLoopError),
    /// The window couldn't be opened.
    Window(OsError),
    /// A window icon's pixels don't make an image of its size, or the system can't make an
    /// icon of them.
    Icon(BadIcon),
    /// The preferences couldn't be read or saved.
    Preferences(PreferencesError),
    /// The bus refused a command the user ran.
    Invoke(InvokeError),
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugin(error) => write!(f, "plugin error: {error}"),
            Self::Node(error) => write!(f, "node error: {error}"),
            Self::NotANode(id) => {
                write!(f, "`{id}` is neither a compute nor a sink plugin")
            }
            Self::AlreadyLoaded(id) => write!(f, "`{id}` is loaded already"),
            Self::UnknownPlugin(id) => write!(f, "no plugin `{id}` is loaded"),
            Self::Step(errors) => {
                let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
                write!(f, "the step failed: {}", messages.join("; "))
            }
            Self::Series(error) => write!(f, "can't plot: {error}"),
            Self::Scale(error) => write!(f, "can't scale the chart: {error}"),
            Self::Renderer(error) => write!(f, "renderer error: {error}"),
            Self::EventLoop(error) => write!(f, "event loop error: {error}"),
            Self::Window(error) => write!(f, "couldn't open the window: {error}"),
            Self::Icon(error) => write!(f, "bad window icon: {error}"),
            Self::Preferences(error) => write!(f, "preferences error: {error}"),
            Self::Invoke(error) => write!(f, "couldn't run the command: {error}"),
        }
    }
}

impl std::error::Error for DesktopError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Plugin(error) => Some(error),
            Self::Node(error) => Some(error),
            Self::Series(error) => Some(error),
            Self::Scale(error) => Some(error),
            Self::Renderer(error) => Some(error),
            Self::EventLoop(error) => Some(error),
            Self::Window(error) => Some(error),
            Self::Icon(error) => Some(error),
            Self::Preferences(error) => Some(error),
            Self::Invoke(error) => Some(error),
            Self::NotANode(_) | Self::AlreadyLoaded(_) | Self::UnknownPlugin(_) | Self::Step(_) => {
                None
            }
        }
    }
}

impl From<PluginError> for DesktopError {
    fn from(error: PluginError) -> Self {
        Self::Plugin(error)
    }
}

impl From<NodeError> for DesktopError {
    fn from(error: NodeError) -> Self {
        Self::Node(error)
    }
}

impl From<SeriesError> for DesktopError {
    fn from(error: SeriesError) -> Self {
        Self::Series(error)
    }
}

impl From<ScaleError> for DesktopError {
    fn from(error: ScaleError) -> Self {
        Self::Scale(error)
    }
}

impl From<RendererError> for DesktopError {
    fn from(error: RendererError) -> Self {
        Self::Renderer(error)
    }
}

impl From<EventLoopError> for DesktopError {
    fn from(error: EventLoopError) -> Self {
        Self::EventLoop(error)
    }
}

impl From<PreferencesError> for DesktopError {
    fn from(error: PreferencesError) -> Self {
        Self::Preferences(error)
    }
}

impl From<InvokeError> for DesktopError {
    fn from(error: InvokeError) -> Self {
        Self::Invoke(error)
    }
}

impl From<OsError> for DesktopError {
    fn from(error: OsError) -> Self {
        Self::Window(error)
    }
}

#[cfg(test)]
mod tests;
