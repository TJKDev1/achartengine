//! The graph, the plugins it runs on wasmtime, and the I/O behind their host calls.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::rc::Rc;

use achart_abi::{Settings, SettingsCodec};
use achart_chart::SeriesInstances;
use achart_core::{
    ChartId, Graph, Journal, NodeDescription, NodeId, Owner, Rng, SeriesId, Timestamp, WindowId,
};
use achart_host::manifest::{Manifest, Permission, Role};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Bus, Clipboard, Commands, Grants, Logs, ModuleDigest, NodeLink, Runtime, Services, StopRecord,
    StopSlot, Unreached, read_commands, read_manifest, read_services, read_settings_schema,
};
use achart_host_wasmtime::{ModuleCompiler, WasmtimeRuntime};
use achart_palette::previews_before_a_pick;
use fonts::Fonts;
use fonts::{Registries, TextMeasurer};

pub use app_state::{AppState, AppStateError};
pub use approval::{CatalogRestart, NotRestarted, Regranted};
pub use catalog::CatalogFailed;
pub use chart_type::{CHART_TYPE_COMMAND, ChartTypeError};
pub use hand_orders::{
    BrokerPorts, HandOrder, HandOrderError, HandOrderRequest, HandOrderState, OrderName,
};
pub(crate) use loading::Loads;
pub use loading::PluginLoaded;
pub use palette::{PaletteProvider, PaletteProviderFailed};
pub use panel_orders::{
    BrokerChoice, PanelConnectError, PanelOrder, PanelOrderOutcome, StopKept, StopQuestion,
};
pub use presses::{PressMark, WindowPresses};
pub(crate) use quotes::cut_error;
pub use quotes::{EntryRef, QuoteState, QuotesStatus};
pub use reload::{ReloadRefused, Reloaded};
pub use review::{PaletteReview, ReviewOutcome};
pub use series::decode_settings;
pub use series_command::{SERIES_COMMAND, SeriesCommandError};
pub use shell::CommandRun;
pub(crate) use shell::{PlainBarMode, ShellBridge, ShellSlot, WasmShell};
pub use strategy_switch::{StrategySwitchError, SwitchedOff};
pub use unload::{Kept, MissingPlugin, UnloadError, Unloaded};
pub use watch::WATCH_INTERVAL;

use self::hand_orders::HandOrders;
use self::panel_orders::PanelRequests;
pub(crate) use self::presses::{Loop, Presses};
use crate::clipboard::SystemClipboard;
use crate::disk::Disk;
use crate::folder_dialog::FileDialogs;
use crate::net::{Network, Tuning, Wake};
use crate::storage::FileStorage;
use crate::trust::TrustMark;
use crate::window::{monotonic_clock, wall_clock_nanos};
use crate::workspace::{LeftOut, WorkspaceFile};
use crate::{DesktopError, Preferences, PreferencesError};
use loading::DevLoad;
pub use older::MAX_LOADED_ROWS;
pub(crate) use older::Shown;
#[cfg(test)]
pub(crate) use panel::Estimate;
#[cfg(test)]
pub(crate) use panel::HUNG_VIEW_TICKS;
pub use panel::PanelDataError;
use panel::ViewWatch;
pub(crate) use panel::{PanelFrame, PanelTheme};
use series::SeriesKind;
pub use settings_stack::{
    AddToChart, AddToChartError, AddedToChart, ChartReset, DefaultsError, EntryError,
    FormWithoutNode, LayerTarget, LoadUpgrade, Narrower, OpenEntry, OpenedEntry, PaneChoice,
    PluginForm, PreferencesUndoError, StackError, Subject, TargetScope, TimeframeOutcome, Variant,
    YourDefaults,
};
use whose::{DevStores, Whose};

/// The fuel each request to a plugin gets: its budget of WebAssembly instructions. It is ten
/// times what the first-plugin guide gives, because a plugin that recomputes its whole output on
/// each update, as the SMA plugin does, spends more the longer the app runs.
pub const FUEL_PER_REQUEST: u64 = 100_000_000;

/// The most memory a plugin may use: 256 MiB.
pub const MEMORY_BYTES: usize = 256 << 20;

/// The graph an app runs, the plugins it loaded, and what their host calls reach: the bus they
/// share, their log, each plugin's store in a [`FileStorage`], and the network.
///
/// An app [loads](Self::load_plugin) each plugin's module once, with the permissions the user
/// approved, then [adds nodes](Self::add_node) that run it, and [steps](Self::step) the graph
/// whenever a source has new data or a call has results.
///
/// It runs the graph's series too, native or plugin: an app adds the kinds it has with
/// [`add_native_series`](Self::add_native_series) and
/// [`load_series_plugin`](Self::load_series_plugin), and gets them ready before each frame with
/// [`before_frame`](Self::before_frame) (ADR 0065).
///
/// It also runs the catalogs of the sources the app's symbol picker lists, outside the graph
/// ([`open_catalog`](Self::open_catalog), ADR 0067), each with a store of its own in a second
/// [`FileStorage`] that no workspace holds, and the quotes of the entries a watchlist shows
/// ([`set_quoted_entries`](Self::set_quoted_entries), ADR 0102).
///
/// A plugin with the panel role runs as a node owned by a window, and between steps the host
/// sends it the theme's lengths, asks it what to draw and passes it input (ADR 0063).
/// [`Windows`](crate::Windows) places the panels, routes their input and draws them; the host
/// keeps each panel's last draw list and asks for a new one only when it may be stale.
pub struct Host {
    graph: Graph,
    runtime: WasmtimeRuntime,
    bus: Bus,
    logs: Logs,
    pub(crate) storage: Rc<RefCell<FileStorage>>,
    /// Each plugin's catalog's store, apart from its nodes' and outside every workspace.
    catalog_storage: Rc<RefCell<FileStorage>>,
    /// Sends plugins' requests and holds their connections and event streams (ADR 0072).
    network: Rc<RefCell<Network>>,
    plugins: BTreeMap<String, Loaded>,
    /// The catalogs the app opened, by plugin id.
    catalogs: BTreeMap<String, catalog::OpenCatalog>,
    /// The palette instances the app started, by plugin id (ADR 0075).
    palettes: BTreeMap<String, palette::OpenPalette>,
    /// The entries the app shows and the instances that quote them (ADR 0102).
    quotes: quotes::Quotes,
    /// What the app set for its panels to show, by node (ADR 0102).
    panel_data: BTreeMap<NodeId, panel::PanelData>,
    /// Each palette instance's store, apart from its nodes' and its catalog's.
    palette_storage: palette::PaletteStores,
    /// Seeds the generator of each catalog, palette instance and quotes instance as it opens.
    /// Nothing replays them, so the numbers need not repeat, and taking them from here keeps the
    /// host from reading the clock.
    catalog_seeds: Rng,
    /// The link of each node that runs a plugin, which says when its calls have results.
    links: links::Links,
    /// What the latest opened workspace couldn't load, which each save keeps.
    pub(crate) left_out: LeftOut,
    pub(crate) workspace_file: WorkspaceFile,
    /// What a save writes the workspace's folder through.
    pub(crate) disk: Disk,
    /// Outcomes of the settings upgrades that loads ran, until the app takes them.
    pub(crate) load_upgrades: Vec<LoadUpgrade>,
    /// The plugins [`unload_plugin_keeping`](Self::unload_plugin_keeping) unloaded, by id, with
    /// their display names, until each loads again.
    removed: BTreeMap<String, String>,
    /// The invocations the deliveries took to no node since the app last took them.
    unreached: Vec<Unreached>,
    /// Whether a palette preview's undo group is open, so that a save would write the preview.
    pub(crate) previewing: bool,
    /// How many graphs replaced the host's first. Each counts its revisions from 0, so what the
    /// palette noted about one says nothing about the next.
    pub(crate) graphs_opened: u64,
    /// The kinds of series the host runs, native or plugin, by kind.
    series_kinds: BTreeMap<String, SeriesKind>,
    /// The kinds of `series_kinds` that can draw a chart's prices, its chart types (#688).
    chart_types: BTreeSet<String>,
    /// The chart the user works in, which the chart-type and series commands mark, if the app
    /// named one.
    command_chart: Option<ChartId>,
    /// The series the user selected, which series commands act on first (ADR 0095).
    command_series: Option<SeriesId>,
    /// An instance of each of the graph's series.
    series: SeriesInstances,
    /// The tool plugins the app loaded, each a kind of drawing, by id (ADR 0048).
    drawings: tools::Drawings,
    /// The tool plugin the app made active, if any, which Installed names (ADR 0064).
    active_tool: Option<String>,
    /// The time of the latest step, or `None` before the first.
    stepped_at: Option<Timestamp>,
    /// Measures panels' text with the renderer's shaper, or `None` if its font didn't load,
    /// when panels' measure calls fail.
    measurer: Option<Rc<TextMeasurer>>,
    fonts: Registries,
    /// Stops a panel's or the shell's hung View and logs a late one, once the app asks for it with
    /// [`watch_views`](Self::watch_views).
    view_watch: Option<ViewWatch>,
    /// The folder or share dialog the app asked for, until it has the answer (#478, #599).
    pub(crate) file_dialogs: FileDialogs,
    /// The user's trust mark, kept outside every plugin-facing API and shown on every trust
    /// screen the app draws (ADR 0064).
    trust_mark: Option<TrustMark>,
    /// The preferences file, which the host owns once the app hands it over (ADR 0062), so a
    /// panel a shell opens reads your defaults from the one copy there is (#633).
    preferences: Option<Preferences>,
    /// Each shell's saved state in this session, by plugin id (ADR 0064, #309).
    shell_states: BTreeMap<String, Vec<u8>>,
    /// The app's shell slot: unused, explicitly `"None"`, or a running/failed shell (ADR 0064).
    shell: ShellSlot,
    /// Monotonic counter of shell Views across every shell started on this host.
    shell_version: u64,
    /// Monotonic counter of shells started on this host, so windows know when a shell changes.
    shell_generation: u64,
    /// Latest theme seen by the shell subsystem, reused when the plain window restarts or swaps.
    last_shell_theme: Option<PanelTheme>,
    /// Latest Installed snapshot, reused when the plain window restarts or swaps shells.
    last_shell_installed: Option<achart_abi::shell::Installed>,
    /// Custom `ShellActions` of the latest started shell, or `None` for the desktop bridge.
    last_shell_actions: Option<Rc<RefCell<dyn achart_host::ShellActions>>>,
    /// What was asked of the sources for older rows, and what their rows cost (ADR 0100).
    older: older::OlderRows,
    /// Whether each of the app's toggle commands is on, as the app set it (ADR 0078).
    app_command_states: BTreeMap<String, bool>,
    /// The developer channel's requests and histories while it is open (ADR 0074), and `None`
    /// while it is closed.
    dev: Option<dev_channel::DevState>,
    /// What the channel's connections ring for the event loop to answer their requests.
    dev_wake: Wake,
    /// The plugins [`begin_load`](Self::begin_load) is compiling on worker threads (#519).
    pub(crate) loads: Loads,
    /// Where panels' copies go and the paste chord reads from (ADR 0009).
    clipboard: Rc<RefCell<dyn Clipboard>>,
    /// The orders the user places by hand, and what became of them (ADR 0105).
    hand_orders: HandOrders,
    /// What panels request of brokers in the user's name (ADR 0105).
    panel_requests: PanelRequests,
    /// The price feeds of the shared account, once it has opened them (ADR 0107).
    feeds: Option<feeds::Feeds>,
    /// Which presses the user meant for the window they went to (ADR 0105).
    pub(crate) presses: Presses,
    /// Whose plugin each id is, the app's or a developer tool's (ADR 0074).
    whose: Whose,
}

/// The network that plugins' calls go through. ureq reads the proxy from the environment, as
/// `ALL_PROXY`, `HTTPS_PROXY` or `HTTP_PROXY` and `NO_PROXY` (ADR 0072).
fn desktop_network() -> Network {
    let proxy = ureq::Proxy::try_from_env();
    Network::new(Tuning::DESKTOP, proxy, Wake::default())
}

/// An empty log that stamps its lines with the wall clock's time.
fn logs_with_wall_clock() -> Logs {
    let logs = Logs::new();
    logs.set_clock(Rc::new(|| Timestamp(wall_clock_nanos())));
    logs
}

/// Runs `start`, which starts an instance of a plugin for `slot`, and notes in `record` how that
/// went. If it failed in a call into the plugin, the plugin counts as stopped until an instance
/// starts for the slot, though this one is gone.
fn note_start<T>(
    record: &StopRecord,
    slot: StopSlot,
    start: impl FnOnce() -> Result<T, DesktopError>,
) -> Result<T, DesktopError> {
    let started = start();
    match &started {
        Ok(_) => record.take_place(slot),
        Err(error) => {
            note_failed_start(record, error);
            record.keep(slot);
        }
    }
    started
}

/// Notes in `record` that its instance failed to start with `error`. The calls into the plugin
/// note their own failures, but a module that didn't start made none.
fn note_failed_start(record: &StopRecord, error: &DesktopError) {
    if let DesktopError::Plugin(error) = error {
        record.note_error(error);
    }
}

/// What a load reads from a plugin's module before compiling it: its manifest, the role its
/// nodes take, and its settings schema, services and commands.
struct ReadPlugin {
    manifest: Manifest,
    role: Role,
    schema: Option<SettingsSchema>,
    services: Services,
    commands: Commands,
    /// The digest of its module, which clears its palette store when the module changes.
    digest: ModuleDigest,
}

impl ReadPlugin {
    /// Reads the plugin in `wasm`. Reading its sections takes far less than compiling it, so
    /// a load does it on the event loop and reports a bad manifest at once.
    fn from_wasm(wasm: &[u8]) -> Result<Self, DesktopError> {
        let manifest = read_manifest(wasm)?;
        // A panel is a node that also draws, so the panel role comes first.
        let role = [Role::Panel, Role::Compute, Role::Sink, Role::Shell]
            .into_iter()
            .find(|role| manifest.roles.contains(role))
            .ok_or_else(|| DesktopError::NotANode(manifest.id.clone()))?;
        Ok(Self {
            schema: read_settings_schema(wasm)?,
            services: read_services(wasm)?,
            commands: read_commands(wasm)?,
            digest: ModuleDigest::of(wasm),
            manifest,
            role,
        })
    }

    /// Pairs the compiled module with its sections and grants without installing it.
    fn compiled(
        self,
        module: <WasmtimeRuntime as Runtime>::Module,
        approved: Vec<Permission>,
        dev_stores: Option<DevStores>,
    ) -> Loaded {
        Loaded {
            module,
            manifest: self.manifest,
            role: self.role,
            schema: self.schema,
            services: self.services,
            commands: self.commands,
            approved,
            dev_stores,
            digest: self.digest,
        }
    }
}

/// A plugin's compiled module and what was read from it, with the user's approval.
#[derive(Clone)]
struct Loaded {
    module: <WasmtimeRuntime as Runtime>::Module,
    manifest: Manifest,
    /// The role its nodes take: panel, else compute, else sink, or shell for a plugin that is
    /// only a shell and has no nodes.
    role: Role,
    schema: Option<SettingsSchema>,
    services: Services,
    commands: Commands,
    approved: Vec<Permission>,
    /// The stores it uses if a developer tool loaded it, or `None` for a plugin of the app's. A
    /// reload keeps them (ADR 0074).
    dev_stores: Option<DevStores>,
    /// The digest of its module, which clears its palette store when the module changes.
    digest: ModuleDigest,
}

impl Host {
    /// An empty graph whose random numbers come from `seed`, with each plugin's store kept in
    /// `storage` and its catalog's in `catalog_storage`. The app picks a folder for the
    /// catalogs' stores that no workspace holds, such as one beside the preferences file, so a
    /// workspace save never deletes them (ADR 0067).
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if wasmtime can't set up a compiler for this machine.
    pub fn new(
        seed: u64,
        storage: FileStorage,
        catalog_storage: FileStorage,
    ) -> Result<Self, DesktopError> {
        Ok(Self::with_runtime(
            seed,
            storage,
            catalog_storage,
            WasmtimeRuntime::new()?,
        ))
    }

    /// An empty graph as [`new`](Self::new) makes, whose plugins run on `runtime`. An app passes
    /// a runtime made with [`WasmtimeRuntime::with_cache`], so a later launch loads its plugins
    /// without compiling them again (ADR 0071), and falls back to [`WasmtimeRuntime::new`] if
    /// the cache's folder can't be made.
    #[must_use]
    pub fn with_runtime(
        seed: u64,
        mut storage: FileStorage,
        catalog_storage: FileStorage,
        runtime: WasmtimeRuntime,
    ) -> Self {
        let measurer = TextMeasurer::new().map(Rc::new);
        storage.track();
        Self {
            graph: Graph::with_seed(seed),
            runtime,
            bus: Bus::new(),
            logs: logs_with_wall_clock(),
            storage: Rc::new(RefCell::new(storage)),
            catalog_storage: Rc::new(RefCell::new(catalog_storage)),
            network: Rc::new(RefCell::new(desktop_network())),
            plugins: BTreeMap::new(),
            catalogs: BTreeMap::new(),
            palettes: BTreeMap::new(),
            quotes: quotes::Quotes::default(),
            panel_data: BTreeMap::new(),
            palette_storage: palette::palette_stores(),
            catalog_seeds: Rng::new(seed),
            links: links::Links::default(),
            left_out: LeftOut::default(),
            workspace_file: WorkspaceFile::default(),
            disk: Disk::default(),
            load_upgrades: Vec::new(),
            removed: BTreeMap::new(),
            unreached: Vec::new(),
            previewing: false,
            graphs_opened: 0,
            series_kinds: BTreeMap::new(),
            chart_types: BTreeSet::new(),
            command_chart: None,
            command_series: None,
            series: SeriesInstances::new(),
            drawings: tools::Drawings::default(),
            active_tool: None,
            stepped_at: None,
            hand_orders: HandOrders::new(Rc::new(wall_clock_nanos), monotonic_clock()),
            panel_requests: PanelRequests::default(),
            feeds: None,
            presses: Presses::new(monotonic_clock()),
            whose: Whose::default(),
            // The font is built into the renderer, so it doesn't fail to load in practice.
            fonts: Registries::new(measurer.as_deref()),
            measurer,
            view_watch: None,
            file_dialogs: FileDialogs::default(),
            trust_mark: None,
            preferences: None,
            shell_states: BTreeMap::new(),
            shell: ShellSlot::Unused,
            shell_version: 0,
            shell_generation: 0,
            last_shell_theme: None,
            last_shell_installed: None,
            last_shell_actions: None,
            app_command_states: BTreeMap::new(),
            older: older::OlderRows::default(),
            dev: None,
            dev_wake: Wake::default(),
            loads: Loads::default(),
            clipboard: default_clipboard(),
        }
    }

    /// A handle that compiles plugins into the module cache on another thread, so the next
    /// launch loads them from it. An app gives it a plugin after [`PluginFolder::install`]
    /// installs or updates it. Compiling takes a few hundred milliseconds, which would stall
    /// the windows on the event loop's thread.
    ///
    /// [`PluginFolder::install`]: crate::PluginFolder::install
    #[must_use]
    pub fn module_compiler(&self) -> ModuleCompiler {
        self.runtime.compiler()
    }

    /// How many plugin modules this host and its [`ModuleCompiler`]s have compiled. One loaded
    /// from the module cache isn't counted, so an app can tell whether a launch compiled its
    /// plugins.
    #[must_use]
    pub fn compile_count(&self) -> u64 {
        self.runtime.compile_count()
    }

    /// Puts panels' copies on `clipboard` and pastes from it, in place of the system clipboard
    /// (ADR 0009). The nodes the host builds from now on write to it, so an app or a test sets
    /// it before it adds any; a test gives a [`MemoryClipboard`](achart_host::MemoryClipboard)
    /// so it never touches the machine's.
    pub fn set_clipboard(&mut self, clipboard: Rc<RefCell<dyn Clipboard>>) {
        self.clipboard = clipboard;
    }

    /// Puts `text` on the clipboard in place of what it held.
    ///
    /// This is for a copy the app itself makes, such as of a plugin's log when the manager asks with
    /// [`ManagerRequest::Copy`](crate::ManagerRequest::Copy). It goes to the clipboard panels copy to
    /// and paste from: the system's, or the one [`set_clipboard`](Self::set_clipboard) gave. An empty
    /// `text` leaves the clipboard as it is.
    ///
    /// The host checks neither a permission nor whether the text may be exported (ADR 0016), as it
    /// does for a panel's copy. The app answers for what it copies.
    ///
    /// `text` mustn't be borrowed from the clipboard the app gave to `set_clipboard`, since writing to
    /// that one while it is borrowed panics.
    ///
    /// # Errors
    ///
    /// Why the clipboard couldn't be written, as when there is no display server. The app may call
    /// again.
    pub fn copy_text(&self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        self.clipboard.borrow_mut().write_text(text)
    }

    /// The text on the clipboard for a paste, or `None` if it holds none or can't be read.
    pub(crate) fn clipboard_text(&self) -> Option<String> {
        // One that can't be read counts as empty, so the paste chord goes on as a key.
        self.clipboard.borrow_mut().read_text().ok().flatten()
    }

    /// Compiles the plugin in `wasm`, or takes it from the module cache, and returns its id,
    /// which its nodes' descriptions name.
    /// Its nodes get the permissions in `approved` that its manifest asks for; an app shows the
    /// user the manifest from [`read_manifest`] first and passes what they approved.
    ///
    /// The plugin's services go on the bus (ADR 0046); [`Bus::unmet_needs`] lists what it
    /// needs that no plugin loaded so far provides. So do its commands (ADR 0052), which
    /// [`Bus::commands`] lists for a [`Keymap`](crate::Keymap).
    ///
    /// Nodes the workspace kept without the plugin start again. If the workspace holds another
    /// settings version of the plugin, the load first migrates it outside undo history, and
    /// [`take_load_upgrades`](Self::take_load_upgrades) reports the changes or why the nodes
    /// stayed unbuilt.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Plugin`] if the manifest, settings schema, services or commands don't
    /// read or wasmtime can't compile the module, [`DesktopError::NotANode`] if the plugin has
    /// none of the compute, sink, panel and shell roles, [`DesktopError::AlreadyLoaded`] if
    /// a plugin with its id is loaded, and [`DesktopError::Compiling`] if
    /// [`begin_load`](Self::begin_load) is compiling one with its id. A plugin that is only a
    /// shell has no nodes: the app starts it with [`start_shell`](Self::start_shell).
    ///
    /// Compiling a plugin the module cache doesn't hold stalls every window while the event loop
    /// waits: 404 ms for the SMA plugin (ADR 0071). An app that loads a plugin
    /// while its windows are open, such as after an install, calls
    /// [`begin_load`](Self::begin_load) instead.
    pub fn load_plugin(
        &mut self,
        wasm: &[u8],
        approved: &[Permission],
    ) -> Result<String, DesktopError> {
        let read = ReadPlugin::from_wasm(wasm)?;
        self.refuse_taken_id(&read.manifest.id)?;
        // Also if it doesn't compile: the id is the user's plugin's.
        self.whose.claim(&read.manifest.id);
        let module = self.runtime.load(wasm)?;
        Ok(self.install_new_plugin(read, module, approved.to_vec(), None))
    }

    /// Refuses a load of plugin `id` while one is loaded or compiling under that id.
    fn refuse_taken_id(&self, id: &str) -> Result<(), DesktopError> {
        if self.plugins.contains_key(id) {
            return Err(DesktopError::AlreadyLoaded(id.to_owned()));
        }
        if self.loads.is_compiling(id) {
            return Err(DesktopError::Compiling(id.to_owned()));
        }
        Ok(())
    }

    /// Installs a plugin that wasn't loaded, first migrating what the workspace kept from
    /// another settings version of it. If the migration fails, the plugin loads for new nodes.
    ///
    /// A migration changes the nodes for good, so for a developer tool, `dev`, it needs the
    /// developer's word if the workspace had something of the plugin before. Without it the nodes
    /// stay unbuilt as they are.
    fn install_new_plugin(
        &mut self,
        read: ReadPlugin,
        module: <WasmtimeRuntime as Runtime>::Module,
        approved: Vec<Permission>,
        dev: Option<DevLoad>,
    ) -> String {
        let id = read.manifest.id.clone();
        let may_upgrade = if let Some(dev) = &dev {
            self.may_upgrade_for_tool(&id, dev.upgrade_nodes)
        } else {
            self.whose.claim(&id);
            true
        };
        let dev_stores = dev.map(|dev| dev.stores);
        let outdated = read
            .schema
            .as_ref()
            .is_some_and(|schema| self.nodes_need_upgrade(&id, schema));
        if !outdated || !may_upgrade {
            return self.install_plugin(read, module, approved, dev_stores);
        }
        let candidate = read.compiled(module, approved, dev_stores);
        let result = self.upgrade_nodes(candidate.clone());
        let installed = result.is_ok();
        self.load_upgrades.push(LoadUpgrade {
            plugin: id.clone(),
            result,
        });
        if installed {
            return id;
        }
        self.install_compiled(candidate)
    }

    /// Puts the plugin `read` describes, compiled to `module`, among the loaded ones, with its
    /// services and commands on the bus, and returns its id.
    fn install_plugin(
        &mut self,
        read: ReadPlugin,
        module: <WasmtimeRuntime as Runtime>::Module,
        approved: Vec<Permission>,
        dev_stores: Option<DevStores>,
    ) -> String {
        self.install_compiled(read.compiled(module, approved, dev_stores))
    }

    fn install_compiled(&mut self, candidate: Loaded) -> String {
        // What stopped the module before says nothing about this one.
        self.logs.forget_stops(&candidate.manifest.id);
        // Ordinary loads and same-version reloads make services and commands available
        // during Init. A migration must wait until the graph accepts the new nodes.
        self.register_plugin(&candidate);
        let Ok(staged) = self.stage_plugin(candidate, None, |id, graph, factory, left_out| {
            let (unbuilt, unconnected) = left_out.parts_mut();
            // Each failed node stays unbuilt with its error. The install still succeeds.
            let _rebuilt = graph.rebuild_unbuilt(id, factory, unbuilt, unconnected);
            Ok::<_, Infallible>(())
        });
        self.publish_plugin(staged)
    }

    fn register_plugin(&self, plugin: &Loaded) {
        let id = &plugin.manifest.id;
        // What's unmet is the app's to ask about, once it has loaded every plugin.
        let _unmet = self.bus.install_services(id, plugin.services.clone());
        self.bus.install_commands(id, plugin.commands.clone());
    }

    /// Starts a node of the loaded plugin `plugin` with `settings`, adds it to the graph
    /// unconnected, and returns its id. Its description names the plugin and holds the
    /// settings at the plugin's settings version, so a workspace can save it. An edit of
    /// another layer keeps the values the node's stack doesn't give it: the edit writes them as
    /// the node's own layer first (ADR 0062). If the plugin has a settings schema and this is
    /// the workspace's first node of it, the workspace copies `your_defaults` in the same undo
    /// step, so the nodes added after it and the edits that reach it resolve over the copy.
    ///
    /// The host can't tell where `settings` come from. If a developer tool loaded the plugin, it
    /// can read them ([`open_dev_channel`](Self::open_dev_channel)), so an app that copies a node
    /// of the user's by itself hands it their texts.
    ///
    /// # Errors
    ///
    /// [`DesktopError::UnknownPlugin`] if no plugin with that id is loaded,
    /// [`DesktopError::Node`] if the settings don't fit the plugin's schema or its Init fails,
    /// [`DesktopError::Settings`] if a layer of your defaults is larger than
    /// [`MAX_LAYER_BYTES`](achart_host::MAX_LAYER_BYTES), and [`DesktopError::Plugin`] if wasmtime
    /// can't start it.
    pub fn add_node(
        &mut self,
        plugin: &str,
        settings: Vec<u8>,
        your_defaults: YourDefaults<'_>,
    ) -> Result<NodeId, DesktopError> {
        let schema = self
            .plugins
            .get(plugin)
            .and_then(|loaded| loaded.schema.as_ref());
        let description = NodeDescription {
            kind: plugin.to_owned(),
            settings,
            settings_version: settings_version(schema),
        };
        let copy = match schema {
            Some(_) => self.defaults_copy(plugin, your_defaults)?,
            None => Vec::new(),
        };
        let node = self.add_started(description, None, copy)?;
        self.note_fresh_node(node);
        Ok(node)
    }

    /// Passes on the responses and stream events the network received since the last step,
    /// answers the claims the nodes made on names in their stores (ADR 0021), wakes every node
    /// whose host calls have results, steps the graph at `now`, then delivers what the plugins
    /// published on the bus during the step (DESIGN §6.4). It also runs the quotes of the entries
    /// the app shows, outside the graph ([`set_quoted_entries`](Self::set_quoted_entries)).
    ///
    /// Orders placed by hand go out here, and nowhere else
    /// ([`order_by_hand`](Self::order_by_hand)).
    ///
    /// `now` must not go back; [`step_time`](crate::step_time) makes one from the wall clock
    /// that doesn't. The app wakes its sources with [`Graph::wake`] before calling this.
    ///
    /// # Errors
    ///
    /// [`DesktopError::Step`] with every node that failed. The bus is delivered either way,
    /// and the graph steps again the next time.
    pub fn step(&mut self, now: Timestamp) -> Result<(), DesktopError> {
        self.unload_left_by_tools();
        self.network.borrow_mut().deliver();
        self.start_storage_step();
        // Before the workspace, so what their prices do to an account shows there in this step.
        self.step_feeds(now);
        // Before the orders are sent, so none goes out that a connection to a broker requested
        // which has ended, and before the panels' nodes are woken for what they hear of that.
        self.end_panel_requests();
        self.end_untaken();
        let graph = &mut self.graph;
        // A node the app removed through `graph_mut` is gone, and its link goes.
        self.links.retain(|&node, linked| {
            linked.is_alive() && (!linked.link.has_results() || graph.wake(node))
        });
        self.send_hand_orders(now);
        // A panel hears the name of its order before any answer to it can reach the panel.
        self.tell_panels();
        let stepped = self.graph.step(now);
        self.settle_claims();
        self.note_hand_answers();
        self.tell_panels();
        // Only now, or a panel would never hear the end of a request that is forgotten.
        self.forget_hand_orders();
        let failed = older::failed_nodes(stepped.as_ref().err().map_or(&[], Vec::as_slice));
        self.note_answers(now, &failed);
        self.note_fuel(now, &failed);
        self.step_quotes(now);
        self.forget_panel_data();
        self.forget_gone_stops();
        self.stepped_at = Some(now);
        self.record_dev_usage(now);
        self.deliver();
        self.refresh_installed_states();
        stepped.map_err(DesktopError::Step)
    }

    /// The time of the latest [`step`](Self::step), or `None` before the first.
    pub(crate) fn stepped_at(&self) -> Option<Timestamp> {
        self.stepped_at
    }

    /// Delivers what is queued on the bus, such as what an input published, as
    /// [`step`](Self::step) does after stepping. Keeps the invocations that reached no node.
    pub fn deliver(&mut self) {
        self.unreached.extend(self.bus.deliver());
    }

    /// Takes the invocations of plugins' commands that reached no node since the last take, in
    /// the order the app ran them, so the app tells the user each command did nothing, once.
    /// An invocation reaches no node when none of its plugin's nodes handled commands at the
    /// delivery, or each one it was for was gone, had failed, or was over
    /// [`MAX_UNREAD_INVOCATIONS`](achart_host::MAX_UNREAD_INVOCATIONS). The app reads them
    /// after a delivery, in [`MultiWindowApp::delivered`](crate::MultiWindowApp::delivered),
    /// or in [`App::before_step`](crate::App::before_step). Every one is an invocation the
    /// app made, so the list grows only with what the app runs.
    pub fn take_unreached(&mut self) -> Vec<Unreached> {
        std::mem::take(&mut self.unreached)
    }

    /// What the network rings when a response or a stream's event waits for the next step.
    /// The event loop sets it to wake itself.
    pub(crate) fn network_wake(&self) -> Wake {
        self.network.borrow().wake().clone()
    }

    /// The graph, to read outputs from.
    #[must_use]
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    /// The graph, to connect, disconnect, wake and remove. Add a plugin's node with
    /// [`add_node`](Self::add_node) instead of [`Graph::add_node`], so its calls' results
    /// wake it, and make the edits that build nodes from their descriptions, such as
    /// [`undo`](Self::undo), through the host or [`with_factory`](Self::with_factory).
    pub fn graph_mut(&mut self) -> &mut Graph {
        &mut self.graph
    }

    /// Hands over the steps run since the last call, as [`Graph::take_journal`] does. The graph
    /// journals every step, so an app that doesn't save its journal still takes it now and then
    /// to keep memory from growing.
    pub fn take_journal(&mut self) -> Journal {
        self.graph.take_journal()
    }

    /// The bus every plugin's node publishes, subscribes and calls services on. The app
    /// delivers it through [`deliver`](Self::deliver), which keeps what reached no node.
    #[must_use]
    pub fn bus(&self) -> &Bus {
        &self.bus
    }

    /// The log lines of every plugin, each stamped with the wall clock's time, and why the host
    /// stopped those it did.
    ///
    /// [`Logs::plugin_lines`] gives one plugin's newest lines, and [`Logs::stopped`] says
    /// whether and why it stopped: a node, panel, series, tool, shell, catalog, palette provider
    /// or quotes of it. That holds until the instance runs again, another takes its place, or the
    /// app takes its node or series out of the graph. One that didn't start, or that the host
    /// closed because it failed, counts until another is in its place or the place is gone. An
    /// edit the graph refuses changes nothing. A new module forgets the stops of instances that
    /// are gone, and unloading the plugin its lines too. [`Logs::stops`] lists every stopped
    /// instance with its place, and [`take_stops_changed`](Self::take_stops_changed) says when to
    /// read it again.
    #[must_use]
    pub fn logs(&self) -> &Logs {
        &self.logs
    }

    /// The manifest of the loaded plugin `plugin`, a node plugin or a series plugin.
    #[must_use]
    pub fn manifest(&self, plugin: &str) -> Option<&Manifest> {
        if let Some(loaded) = self.plugins.get(plugin) {
            return Some(&loaded.manifest);
        }
        self.series_kinds.get(plugin)?.manifest()
    }

    /// The commands of the loaded node plugin `plugin`'s `achart.commands` section.
    pub(crate) fn plugin_commands(&self, plugin: &str) -> Option<&Commands> {
        self.plugins.get(plugin).map(|loaded| &loaded.commands)
    }

    /// Whether a node of `plugin` may run on a chart before the user picks it, for the preview
    /// of a palette row (#849). It can do nothing outside the graph: its manifest passes
    /// [`previews_before_a_pick`], the user granted all it asks for, and it has no service or
    /// command. A service could make another plugin act for it, and a node reports its commands'
    /// state for every node of the plugin.
    pub(crate) fn may_preview_unpicked(&self, plugin: &str) -> bool {
        self.plugins.get(plugin).is_some_and(|loaded| {
            let grants = Grants::new(&loaded.manifest, &loaded.approved);
            let asked = &loaded.manifest.permissions;
            previews_before_a_pick(&loaded.manifest)
                && asked.iter().all(|permission| grants.allows(permission))
                && loaded.services.is_empty()
                && loaded.commands.is_empty()
        })
    }

    /// The permissions the loaded plugin `plugin` runs with: those its manifest asks for and the
    /// user approved. A series plugin runs with none (ADR 0065). `None` if no plugin with that
    /// id is loaded.
    #[must_use]
    pub fn grants(&self, plugin: &str) -> Option<Grants> {
        if let Some(loaded) = self.plugins.get(plugin) {
            return Some(Grants::new(&loaded.manifest, &loaded.approved));
        }
        let manifest = self.series_kinds.get(plugin)?.manifest()?;
        Some(Grants::new(manifest, &[]))
    }

    /// Whether `node` is a live panel node in the graph.
    pub(crate) fn is_panel(&self, node: NodeId) -> bool {
        self.links
            .get(&node)
            .is_some_and(|linked| linked.is_alive() && linked.panel.is_some())
    }

    /// The link of the live plugin node `node`, for routing a targeted command invocation to it.
    pub(crate) fn node_link(&self, node: NodeId) -> Option<&NodeLink> {
        self.links
            .get(&node)
            .filter(|linked| linked.is_alive())
            .map(|linked| &linked.link)
    }

    /// Opens a panel of `plugin` in `window`, resolving its initial settings from its settings
    /// stack if it declares a schema, or using empty settings if it declares none. Its first
    /// node in the workspace copies your defaults from the preferences the host owns, as
    /// [`add_resolved`](Self::add_resolved) does (ADR 0062).
    pub(crate) fn open_panel_resolved(
        &mut self,
        plugin: &str,
        window: WindowId,
    ) -> Result<NodeId, DesktopError> {
        let loaded = self
            .plugins
            .get(plugin)
            .ok_or_else(|| DesktopError::UnknownPlugin(plugin.to_owned()))?;
        if loaded.role != Role::Panel {
            return Err(DesktopError::NotAPanel(plugin.to_owned()));
        }
        if let Some(schema) = &loaded.schema {
            let owner = Some(Owner::Window(window));
            let Some(saved) = self
                .preferences
                .as_ref()
                .map(|preferences| preferences.your_defaults(plugin, schema))
            else {
                return self.add_resolved(plugin, owner, YourDefaults::none());
            };
            return self.add_resolved(plugin, owner, saved.as_your_defaults());
        }
        let settings = Settings::new()
            .encode()
            .map_err(|_too_large| StackError::Unencodable)?;
        self.add_panel(plugin, settings, window)
    }

    /// An empty placeholder sharing this host's lightweight handles, used while the real host is
    /// temporarily moved into the shell's [`ShellBridge`] during a synchronous WASM call.
    pub(crate) fn placeholder(&self) -> Self {
        Self {
            graph: Graph::with_seed(0),
            runtime: self.runtime.clone(),
            bus: self.bus.clone(),
            logs: self.logs.clone(),
            storage: Rc::clone(&self.storage),
            catalog_storage: Rc::clone(&self.catalog_storage),
            network: Rc::clone(&self.network),
            plugins: BTreeMap::new(),
            catalogs: BTreeMap::new(),
            palettes: BTreeMap::new(),
            quotes: quotes::Quotes::default(),
            panel_data: BTreeMap::new(),
            palette_storage: Rc::clone(&self.palette_storage),
            catalog_seeds: Rng::new(0),
            links: links::Links::default(),
            left_out: LeftOut::default(),
            workspace_file: WorkspaceFile::default(),
            disk: Disk::default(),
            load_upgrades: Vec::new(),
            removed: BTreeMap::new(),
            unreached: Vec::new(),
            previewing: false,
            graphs_opened: 0,
            series_kinds: BTreeMap::new(),
            chart_types: BTreeSet::new(),
            command_chart: None,
            command_series: None,
            series: SeriesInstances::new(),
            drawings: tools::Drawings::default(),
            active_tool: None,
            stepped_at: None,
            hand_orders: HandOrders::new(Rc::new(wall_clock_nanos), monotonic_clock()),
            panel_requests: PanelRequests::default(),
            feeds: None,
            presses: Presses::new(monotonic_clock()),
            whose: Whose::default(),
            measurer: None,
            fonts: Registries::default(),
            view_watch: None,
            file_dialogs: FileDialogs::default(),
            trust_mark: None,
            preferences: None,
            shell_states: BTreeMap::new(),
            shell: ShellSlot::Unused,
            shell_version: 0,
            shell_generation: 0,
            last_shell_theme: None,
            last_shell_installed: None,
            last_shell_actions: None,
            app_command_states: BTreeMap::new(),
            older: older::OlderRows::default(),
            dev: None,
            dev_wake: Wake::default(),
            loads: Loads::default(),
            clipboard: Rc::clone(&self.clipboard),
        }
    }

    /// The settings schema of each loaded plugin that declares one, node or series, and of each
    /// native series kind, by id in byte order, for
    /// [`Preferences::pages`](crate::Preferences::pages).
    pub fn settings_schemas(&self) -> impl Iterator<Item = (&str, &SettingsSchema)> {
        let mut schemas: BTreeMap<&str, &SettingsSchema> = self
            .plugins
            .iter()
            .filter_map(|(id, loaded)| loaded.schema.as_ref().map(|schema| (id.as_str(), schema)))
            .collect();
        for (id, kind) in &self.series_kinds {
            if let Some(schema) = kind.schema() {
                schemas.entry(id.as_str()).or_insert(schema);
            }
        }
        schemas.into_iter()
    }

    /// Sets the user's [`TrustMark`], or clears it with `None`.
    ///
    /// The app hands [`trust_mark`](Self::trust_mark) to every trust screen it opens, such as
    /// [`PermissionPrompt::with_trust_mark`](crate::PermissionPrompt::with_trust_mark) and
    /// [`PluginManager::with_trust_mark`](crate::PluginManager::with_trust_mark). The host
    /// never exposes the mark to any plugin or writes it into a workspace (ADR 0064).
    pub fn set_trust_mark(&mut self, mark: Option<TrustMark>) {
        self.trust_mark = mark;
    }

    /// Hands the host the preferences file, which it owns from then on (ADR 0062). The app
    /// opens the file at startup and hands it over before it adds nodes or starts a shell, then
    /// reads and changes it through [`preferences`](Self::preferences) and
    /// [`preferences_mut`](Self::preferences_mut), so every add, including a panel a shell
    /// opens, reads your defaults from the same file. Returns the preferences it held before.
    pub fn set_preferences(&mut self, preferences: Preferences) -> Option<Preferences> {
        self.preferences.replace(preferences)
    }

    /// The preferences file, or `None` before the app hands it over with
    /// [`set_preferences`](Self::set_preferences).
    #[must_use]
    pub fn preferences(&self) -> Option<&Preferences> {
        self.preferences.as_ref()
    }

    /// The preferences file, to change, or `None` before the app hands it over with
    /// [`set_preferences`](Self::set_preferences). Change your defaults with
    /// [`set_your_defaults`](Self::set_your_defaults) instead, which records the change in the
    /// workspace's history.
    pub fn preferences_mut(&mut self) -> Option<&mut Preferences> {
        self.preferences.as_mut()
    }

    /// Runs `edit` with the host and the preferences it holds, or returns
    /// [`PreferencesError::NotHeld`] as `not_held` makes it. The preferences are out of the host
    /// while `edit` runs, so it can borrow both: `edit` reads and writes them through its
    /// argument, since [`preferences`](Self::preferences) gives `None` until it returns.
    pub(crate) fn with_preferences<T, E>(
        &mut self,
        not_held: impl FnOnce(PreferencesError) -> E,
        edit: impl FnOnce(&mut Self, &mut Preferences) -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(mut preferences) = self.preferences.take() else {
            return Err(not_held(PreferencesError::NotHeld));
        };
        let made = edit(self, &mut preferences);
        self.preferences = Some(preferences);
        made
    }

    /// The user's [`TrustMark`], if set.
    #[must_use]
    pub fn trust_mark(&self) -> Option<&TrustMark> {
        self.trust_mark.as_ref()
    }
}

/// The settings version the nodes of a plugin with `schema` resolve their settings for: the
/// schema's, or 1 for a plugin that declares none (ADR 0062).
fn settings_version(schema: Option<&SettingsSchema>) -> u32 {
    schema.map_or(1, |schema| schema.version)
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("plugins", &self.plugins.keys().collect::<Vec<_>>())
            .field("nodes_with_links", &self.links.keys().collect::<Vec<_>>())
            .field("catalogs", &self.catalogs.keys().collect::<Vec<_>>())
            .field("palettes", &self.palettes.keys().collect::<Vec<_>>())
            .field(
                "series_kinds",
                &self.series_kinds.keys().collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

/// The clipboard a host starts with: the system's, or in this crate's tests one in memory, so a
/// test that copies or pastes without setting one never touches the machine's.
fn default_clipboard() -> Rc<RefCell<dyn Clipboard>> {
    if cfg!(test) {
        Rc::new(RefCell::new(achart_host::MemoryClipboard::default()))
    } else {
        Rc::new(RefCell::new(SystemClipboard::default()))
    }
}

mod app_state;
mod approval;
mod catalog;
mod chart_source;
mod chart_type;
mod claims;
mod dev_channel;
pub(crate) use dev_channel::AppView;
pub(crate) mod factory;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the shared account will open them (ADR 0107)")
)]
mod feeds;
mod fonts;
mod hand_orders;
mod legend_title;
mod links;
pub(crate) mod loading;
mod older;
mod palette;
mod panel;
mod panel_orders;
mod presses;
mod quotes;
mod reload;
mod restarts;
mod review;
mod series;
mod series_command;
mod settings_stack;
mod shell;
mod strategy_switch;
mod toggle;
pub(crate) mod tools;
mod unload;
mod watch;
mod whose;
mod wires;

#[cfg(test)]
pub(crate) mod tests;
