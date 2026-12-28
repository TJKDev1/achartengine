//! Native desktop host of AChartEngine (DESIGN §4.7, ADR 0023, ADR 0053).
//!
//! A [`Host`] holds what an app on the engine runs: the graph, the plugins it loaded on
//! wasmtime, the bus they share, and the real I/O behind `achart-host`'s backends:
//! [`FileStorage`], which keeps each plugin's store in a file under a folder the app picks, and
//! a network that sends plugins' HTTP requests and holds their WebSocket connections and event
//! streams on worker threads (ADR 0072).
//! [`Host::step`] wakes the nodes whose calls have results, steps the graph and delivers the
//! bus, in that order. The edits that build nodes from their descriptions, such as
//! [`Host::undo`], go through the host's factory, and [`Host::open_workspace`] and
//! [`Host::save_workspace`] open and save a workspace's folder (ADR 0055). The app asks the
//! user for the folder with [`Host::choose_folder`], which shows the system's folder dialog
//! without blocking the loop.
//!
//! [`run`] opens a window and drives an [`App`] from winit's event loop: on each tick the app
//! wakes its sources and the host steps, the window's input goes through the frontend's
//! [`InputTranslator`](achart_frontend_wgpu::InputTranslator) to the app, and each frame the app
//! builds a draw list that `achart-frontend-wgpu` renders. The charts such an app shows are
//! `achart-chart`'s [`ChartView`](achart_chart::ChartView)s: the graph's series in each chart's
//! panes, native or plugin, which the user pans, zooms and reads with a crosshair. The host
//! runs those series and gets them ready before each frame ([`Host::before_frame`], ADR 0065).
//!
//! [`run_windows`] runs a [`MultiWindowApp`] in several windows on the one host, all drawn with
//! one GPU device. [`Windows`] keeps such an app's windows: the charts each lays out, which
//! chart has the keyboard, charts moving between windows, and linked charts following each
//! other's crosshair and symbol across windows through the bus.
//! The user's [`Preferences`] keep the app's settings, each plugin's and their changes to the
//! keybindings in one file. A [`PaletteLayer`] draws the command palette over a window's shell
//! and panels and takes the window's input while open, and [`PaletteHistoryFile`] keeps its
//! recent picks beside the preferences, outside every workspace, with [`PALETTE_HISTORY`] to
//! turn it off in app settings (ADR 0075). A [`Keymap`] says which of the app's and the
//! plugins' commands a key press runs. The theme, its overlays and the mode are app settings
//! the user switches while the app runs, and a [`ThemeStack`] builds the theme from them and
//! the theme files (ADR 0056, ADR 0060).
//!
//! Call [`Host::set_fonts`] before starting the loop to add app fonts to bundled Inter.
//! With the default `system-fonts` feature, the loop also looks up unregistered names in
//! the active themes at their token weights. Return [`MultiWindowApp::chart_windows`] for
//! chart overrides and [`MultiWindowApp::window_theme`] for window overrides. Disabling
//! default features limits selection to fonts the app supplies and Inter.
//!
//! A [`PluginFolder`] installs plugins from `.wasm` files and keeps what the user approved for
//! each. The trust screens, a [`PermissionPrompt`] and a [`PluginManager`], show the user what
//! a plugin may do and take their answer, drawn with `achart-ui` and the theme's tokens, with
//! the user's [`TrustMark`] pinned at the heading when set (ADR 0059, ADR 0063, ADR 0064). A
//! [`SettingsScreen`] draws a node's settings form from the stack the host resolves it from,
//! and turns the user's input into edits of it (ADR 0062). [`Dialogs`] shows the app's
//! messages and confirms over its windows (#277, ADR 0059, ADR 0063).
//!
//! [`Host::open_dev_channel`] opens the developer control channel, a local socket through which
//! the user's own developer tools steer the running app (ADR 0074); the [`DevChannel`] it returns
//! closes the channel when dropped.
//!
//! Like the frontend, the crate is native only and stays out of the `wasm32` checks (D1).

mod cache_key;
mod clipboard;
mod dev_channel;
mod dialog;
mod disk;
mod folder_dialog;
mod form;
mod grants_file;
mod host;
mod install;
#[cfg(any(target_os = "macos", test))]
mod keychain;
mod keymap;
mod locks;
mod net;
mod palette;
mod palette_history;
mod settings;
mod share;
mod share_dialog;
mod shell;
mod storage;
mod theme;
mod trust;
mod window;
mod windows;
mod workspace;

/// How the connection stands that a source's quotes come from, in [`QuotesStatus::Running`].
pub use achart_abi::ConnectionState;
pub use achart_abi::orders::OrderRequest;
/// What a panel asks the pointer to show, and where its focused text field is, which
/// [`Windows::cursor`] and [`Windows::text_area`] give (ADR 0063).
pub use achart_abi::panel::{Cursor, TextArea};
pub use achart_host::NewOrder;
/// The plugin runtime and its module cache, which an app sets up and passes to
/// [`Host::with_runtime`] (ADR 0071).
pub use achart_host_wasmtime::{CacheError, MODULE_CACHE_BYTES, ModuleCompiler, WasmtimeRuntime};
/// The palette's types an app passes to and takes from a [`PaletteLayer`] (ADR 0075).
pub use achart_palette::{
    AppCommand, CommandOwner, Intents, NoIntents, Palette, PaletteAction, PaletteEffect,
    PaletteSetting, PluginCommand, QueryContext, SettingTarget, Sources,
};
/// Palette history and scope types used by [`PaletteHistoryFile`] and [`ShellEffect`] (ADR 0075).
pub use achart_palette::{
    History, HistoryEntry, HistoryError, HistoryWarning, MAX_HISTORY_ENTRIES, PaletteRow, RowId,
    Scope, Sensitivity,
};
/// Where a [`ColourPicker`] opens.
pub use achart_ui::CardPlace;
pub use achart_view::Beside;
pub use achart_workspace::{
    FramePosition, FrameSize, MAX_WINDOW_KEY, ReadWarning, SavedTheme, SavedWindow, THEME_PLUGIN,
    ThemeScope, ViewportProblem, WindowFrame, WindowsError, check_windows,
};
pub use cache_key::{CacheKeyError, ModuleCacheKey, module_cache_key};
pub use dev_channel::{DevChannel, DevChannelError, HELLO_WITHIN, MAX_CONNECTIONS, OUT_FOLDER};
pub use dialog::{
    Answer, Answered, Confirm, ConfirmId, ConfirmStyle, DialogError, DialogPart, DialogResponse,
    Dialogs,
};
pub use folder_dialog::{
    DialogBusy, DialogId, FolderAnswer, FolderDialog, FolderPurpose, FolderRequest,
};
pub use form::{
    ColourPicker, FormContext, FormEdit, FormFrame, FormResponse, PickerColours, PickerFrame,
    PickerResponse, SettingsScreen, colour_label, target_label,
};
pub use grants_file::{Approval, DamagedGrants, MAX_HOST_LEN, valid_host};
pub use host::{
    AddToChart, AddToChartError, AddedToChart, AppState, AppStateError, BrokerChoice, BrokerPorts,
    CHART_TYPE_COMMAND, CatalogFailed, CatalogRestart, ChartReset, ChartTypeError, CommandRun,
    DefaultsError, EntryError, EntryRef, FUEL_PER_REQUEST, FormWithoutNode, HandOrder,
    HandOrderError, HandOrderRequest, HandOrderState, Host, Kept, LayerTarget, LoadUpgrade,
    MAX_LOADED_ROWS, MEMORY_BYTES, MissingPlugin, Narrower, NotRestarted, OpenEntry, OpenedEntry,
    OrderName, PaletteProvider, PaletteProviderFailed, PaletteReview, PaneChoice,
    PanelConnectError, PanelDataError, PanelOrder, PanelOrderOutcome, PluginForm, PluginLoaded,
    PreferencesUndoError, PressMark, QuoteState, QuotesStatus, Regranted, ReloadRefused, Reloaded,
    ReviewOutcome, SERIES_COMMAND, SeriesCommandError, StackError, StopKept, StopQuestion,
    StrategySwitchError, Subject, SwitchedOff, TargetScope, TimeframeOutcome, UnloadError,
    Unloaded, Variant, WATCH_INTERVAL, WindowPresses, YourDefaults, decode_settings,
};
pub use install::{
    InstallError, InstalledPlugin, Listed, MAX_PLUGIN_BYTES, MAX_VERSION_LEN, PluginFile,
    PluginFolder, Replaces, valid_version,
};
pub use keymap::{
    Binding, BoundBy, CommandRef, KeyOverride, KeyOverrides, Keymap, Owner, Platform,
    PrimaryModifier, ReservedAction, ReservedChords, chord_from_text, chord_label, chord_text,
    default_inspect_chord, default_shell_chord,
};
pub use palette::{
    ASK_CHART_AND_PRICES_SETTING, ASK_QUESTION_ONLY_SETTING, PALETTE_COMMANDS, PALETTE_PROVIDERS,
    PIN_COMMAND, PaletteAdd, PaletteAddError, PaletteAdded, PaletteCommand, PaletteContext,
    PaletteKeys, PaletteLayer, PaletteLayerFrame, PaletteLayerResponse, PalettePlan,
    PaletteProviders, PaletteSources, PlanError, PlanRan, PlanSources, ProvidersContext,
    ProvidersTick, RunAppCommand, SEARCH_AS_YOU_TYPE_SETTING, SEARCH_DEBOUNCE_NANOS, StepError,
    UNDO_COMMAND, palette_command, run_palette_command,
};
pub use palette_history::{
    PALETTE_HISTORY, PALETTE_HISTORY_FILE, PALETTE_HISTORY_SETTING, PaletteCatalog,
    PaletteHistoryError, PaletteHistoryFile, palette_history_enabled, palette_history_field,
};
pub use settings::{DamagedLine, Preferences, PreferencesError, SavedDefaults, SettingsPage};
pub use share::{
    DEFAULTS_FOLDER, IgnoredLocal, ImportLine, ImportOutcome, ImportPreview, ImportTarget, Keep,
    LineNeed, MAX_SETUP_BYTES, MAX_SETUP_FILES, MAX_SHARE_FILE_BYTES, MigrationNote, NamedShare,
    PRESETS_FOLDER, PlannedChange, PlannedChart, PlannedNode, PlannedToken, PluginIssue,
    PresetChoice, PresetError, PresetId, ReadSetup, RiskMark, SETUP_MANIFEST, SetupError,
    SetupImportOutcome, SetupImportPreview, SetupImportTarget, SetupKeep, SetupWarning,
    ShareExportError, ShareFileError, ShareImportError, UserShareFolders, export_overlay,
    export_theme, read_setup_folder, read_share_file, upstream_of_live_brokers,
};
pub use share_dialog::{SHARE_EXTENSION, ShareAnswer, ShareDialog, SharePurpose, ShareRequest};
pub use shell::{SHELL, SHELL_SETTING, ShellChoice, ShellContext, shell_field};
pub use storage::FileStorage;
pub use theme::{
    APPEARANCE, Appearance, BundledThemes, FileProblem, FolderProblem, ListedTheme, MAX_BASES,
    MAX_OVERLAYS, MODE_SETTING, ModeSetting, OVERLAYS_SETTING, THEME_FILE, THEME_SETTING,
    THEMES_FOLDER, ThemeFiles, ThemeList, ThemeOptions, ThemeOrigin, ThemeProblem, ThemeSource,
    ThemeStack, appearance_fields,
};
pub use trust::{
    BundledRow, BundledState, Choice, ConfirmLevel, DEVELOPER_TOOL_CLICK_DELAY, Decision,
    ManagerRequest, ManagerResponse, ManagerRow, ManagerStage, PermissionPrompt, PermissionText,
    PluginManager, PromptItem, PromptStage, Purpose, Requester, RowState, Screen, ToolName,
    TrustMark, TrustMarkError, describe, describe_host,
};
pub use window::{
    App, DOUBLE_CLICK, FileDrop, MultiWindowApp, WindowIcon, WindowOptions, monotonic_clock, run,
    run_windows, step_time,
};
pub use windows::{
    ChartWindow, ContextPress, HiddenPanel, InspectedObject, InspectedSetting, InspectedToken,
    Inspection, NewChart, PanelAnchor, PlacedPanel, Placement, Routed, ShellEffect, SymbolChanged,
    SymbolRequest, TimeZone, TimeframeRefusal, WindowError, WindowKey, Windows,
    layout_edit_windows, place_palette,
};
/// The size of a window in logical pixels, which [`App`] and [`MultiWindowApp`] take.
pub use winit::dpi::LogicalSize;
pub use workspace::{
    LayerMigration, Opened, PLUGINS_FOLDER, WORKSPACE_FILE, WorkspaceError, WorkspaceSummary,
    holds_only_stores,
};

use core::fmt;

use achart_chart::ChartError;
use achart_core::{NodeError, RunError, SeriesError};
use achart_frontend_wgpu::RendererError;
use achart_host::{InvokeError, PluginError};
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
    /// The plugin has none of the compute, sink and panel roles, so it can't be a node.
    NotANode(String),
    /// The plugin has no panel role, so it can't open in a window as a panel.
    NotAPanel(String),
    /// The plugin has no shell role, so it can't be the app's shell.
    NotAShell(String),
    /// The plugin has no series role, so it can't draw a series.
    NotASeries(String),
    /// No tool plugin of this id is loaded, so it can't be the active tool.
    NotATool(String),
    /// A plugin with this id is loaded already.
    AlreadyLoaded(String),
    /// A load of a plugin with this id is compiling (#519). The app waits for
    /// [`App::plugin_loaded`] or cancels it with [`Host::cancel_load`].
    Compiling(String),
    /// No plugin with this id is loaded.
    UnknownPlugin(String),
    /// A developer tool loaded the plugin with this id, so it takes no module, no watched file and
    /// no approval of the app's (ADR 0074). The app can unload it, and then load its own.
    DeveloperTools(String),
    /// A new build of a loaded plugin's module can't replace the one it runs (#261).
    Reload(ReloadRefused),
    /// A live settings upgrade failed. The old graph and module remain active.
    Migration(achart_core::MigrationError),
    /// Nodes failed in a step, in the order they ran.
    Step(Vec<RunError>),
    /// A chart couldn't act on input or draw.
    Chart(ChartError),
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
    /// A failure stopped the app, and the app's save in its last call failed too.
    Exit {
        /// What stopped the app.
        failure: Box<DesktopError>,
        /// Why the save failed.
        save: Box<DesktopError>,
    },
    /// A settings stack couldn't resolve, or the host refused an edit of one (ADR 0062).
    Settings(StackError),
    /// The graph refused an edit of a series.
    Series(SeriesError),
}

impl fmt::Display for DesktopError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plugin(error) => write!(f, "plugin error: {error}"),
            Self::Node(error) => write!(f, "node error: {error}"),
            Self::NotANode(id) => {
                write!(f, "`{id}` is none of a compute, a sink and a panel plugin")
            }
            Self::NotAPanel(id) => write!(f, "`{id}` isn't a panel plugin"),
            Self::NotAShell(id) => write!(f, "`{id}` isn't a shell plugin"),
            Self::NotASeries(id) => write!(f, "`{id}` isn't a series plugin"),
            Self::NotATool(id) => write!(f, "no tool plugin `{id}` is loaded"),
            Self::AlreadyLoaded(id) => write!(f, "`{id}` is loaded already"),
            Self::Compiling(id) => write!(f, "`{id}` is still compiling"),
            Self::UnknownPlugin(id) => write!(f, "no plugin `{id}` is loaded"),
            Self::DeveloperTools(id) => {
                write!(f, "a developer tool loaded `{id}`; unload it first")
            }
            Self::Reload(refused) => write!(f, "can't reload the plugin: {refused}"),
            Self::Migration(error) => write!(f, "cannot migrate plugin nodes: {error}"),
            Self::Step(errors) => {
                let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
                write!(f, "the step failed: {}", messages.join("; "))
            }
            Self::Chart(error) => write!(f, "{error}"),
            Self::Renderer(error) => write!(f, "renderer error: {error}"),
            Self::EventLoop(error) => write!(f, "event loop error: {error}"),
            Self::Window(error) => write!(f, "couldn't open the window: {error}"),
            Self::Icon(error) => write!(f, "bad window icon: {error}"),
            Self::Preferences(error) => write!(f, "preferences error: {error}"),
            Self::Invoke(error) => write!(f, "couldn't run the command: {error}"),
            Self::Exit { failure, save } => {
                write!(f, "{failure}, and the save before exiting failed: {save}")
            }
            Self::Settings(error) => write!(f, "settings error: {error}"),
            Self::Series(error) => write!(f, "series error: {error}"),
        }
    }
}

impl std::error::Error for DesktopError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Plugin(error) => Some(error),
            Self::Node(error) => Some(error),
            // `Display` already prints the chart error's message, so the chain skips to its cause
            // instead of printing it twice.
            Self::Chart(error) => error.source(),
            Self::Renderer(error) => Some(error),
            Self::EventLoop(error) => Some(error),
            Self::Window(error) => Some(error),
            Self::Icon(error) => Some(error),
            Self::Preferences(error) => Some(error),
            Self::Invoke(error) => Some(error),
            // `Display` prints both errors, and the chain goes on from the failure.
            Self::Exit { failure, .. } => failure.source(),
            Self::Settings(error) => Some(error),
            Self::Series(error) => Some(error),
            Self::Reload(refused) => Some(refused),
            Self::Migration(error) => Some(error),
            Self::NotANode(_)
            | Self::NotAPanel(_)
            | Self::NotAShell(_)
            | Self::NotASeries(_)
            | Self::NotATool(_)
            | Self::AlreadyLoaded(_)
            | Self::Compiling(_)
            | Self::UnknownPlugin(_)
            | Self::DeveloperTools(_)
            | Self::Step(_) => None,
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

impl From<ChartError> for DesktopError {
    fn from(error: ChartError) -> Self {
        Self::Chart(error)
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
