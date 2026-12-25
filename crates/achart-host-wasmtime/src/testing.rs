//! A harness for a plugin's tests: build the plugin for wasm32, run it on wasmtime as a graph
//! node, and check that it gives the same outputs as the native node it wraps.
//!
//! It needs the `testing` feature, so a plugin adds this crate as a dev-dependency with
//! `features = ["testing"]`. A test then builds the plugin with [`build_plugin!`], makes a node
//! of it with [`plugin_node`], and runs it beside its native build with [`compare`]. A test that
//! checks what the plugin logs, stores or fetches makes the node with [`plugin_node_in`]
//! instead, which runs it in a [`TestHost`]. A source's test opens its catalog with
//! [`plugin_catalog_in`] and pages through it over the host's bus (ADR 0067). The test plugins under `plugins/` and
//! `crates/achart-host-wasmtime/test-plugins` do this. A tool plugin's test runs it with
//! [`plugin_tool`] and compares its calls with the native tool's (ADR 0048), and a series
//! plugin's test runs it with [`plugin_series`] beside the native series (ADR 0065), draws
//! both on the same [`frames`] and compares them with [`exact_text`]. A panel plugin's test
//! runs it with [`plugin_panel_in`], as a node and a panel on one instance (ADR 0063), and a
//! shell plugin's test runs it with [`plugin_shell_in`], whose calls go to the test's
//! [`PluginShell`] (ADR 0064). Single-node recordings captured through
//! [`NodeLink::start_recording`] replay against a compiled WASM module with [`replay`],
//! [`replay_with`], [`replay_bytes`], and [`replay_file`] (#262, ADR 0074).
//!
//! [`build_plugin!`]: crate::build_plugin

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock, PoisonError};

use achart_core::{
    Change, Context, Dataset, Graph, Input, Node, NodeDescription, NodeError, NodeId, Schema,
    Timestamp,
};
mod frames;
mod replay;

/// The tool [`plugin_tool`] returns.
pub use achart_host::PluginTool;
/// The permissions a [`TestHost`]'s user approves.
pub use achart_host::manifest::Permission;
use achart_host::manifest::Role;
/// Reads the settings schema in a plugin's module, so a test can check what the plugin declares
/// (ADR 0040).
pub use achart_host::read_settings_schema;
/// Puts a custom section in a plugin's module in place of any of that name, so a test can run
/// the plugin's code under another manifest (#370).
pub use achart_host::with_section;
/// The series [`plugin_series`] returns, what its calls return, and the host it runs with.
pub use achart_host::{Binding, NoHostCalls, PluginSeries, SeriesCallError};
/// What a [`TestHost`] holds, and the link [`plugin_node_in`] returns.
pub use achart_host::{
    Bus, CannedNet, CannedSecrets, CannedSocket, Claims, Delivered, HttpResponse, Listener,
    LogAuthor, LogLine, Logs, MemoryClipboard, MemoryStorage, NodeLink, Secret, SecretKind,
    SentMessage, SocketEvents, SocketMessage,
};
/// Reads the commands a plugin offers, what the app sends when it runs one and who started it,
/// and the messages of the engine's topics (ADR 0052).
pub use achart_host::{
    ChartPoint, CommandFlags, Commands, Invocation, InvokeError, InvokedBy, PluginCommands,
    read_commands, topics,
};
/// Single-node recording and replay types from `achart-host` (#262, ADR 0074).
pub use achart_host::{
    DEFAULT_REPLAY_MEMORY_BYTES, DEFAULT_REPLAY_START_FUEL, HostCallKind, MAX_RECORDING_BYTES,
    NodeReplayError, PortHash, RECORDING_FORMAT_VERSION, RecordConfig, RecordError,
    RecordedCallResult, RecordedHostCall, RecordedOutputsFor, RecordedStep, Recording,
    RecordingDecodeError, RecordingEncodeError, ReplayOptions, ReplayPhase, ReplayReport,
    StepOutcome, StoreReadMarker, dataset_hash, outputs_hash, replay_node,
};
/// Reads the services a plugin provides and needs, and what the bus reports about them
/// (ADR 0046).
pub use achart_host::{Dependent, NeedProblem, Provider, UnmetNeed, read_services};
use achart_host::{
    Grants, HostServices, Limits, PluginError, PluginNode, Runtime, check_settings_for,
    read_manifest,
};
/// A source's catalog, which [`plugin_catalog_in`] opens, the answer to a call to it, and what
/// checks the entries it lists (ADR 0067).
pub use achart_host::{InvalidEntry, PluginCatalog, Reply, catalog, check_entry};
/// What [`plugin_shell_in`] returns, what its messages carry and return, and what carries out
/// its calls.
pub use achart_host::{
    MAX_SHELL_STATE_BYTES, PluginShell, ShellActions, ShellCallError, ShellFailure, shell,
};
/// What [`plugin_panel_in`] returns, what its messages carry and return, and the measurer it
/// takes.
pub use achart_host::{Measure, Metrics, PanelCallError, PluginPanel, Run, SharedPlugin, panel};
/// A palette provider, which [`plugin_palette_in`] opens, its store and its contracts
/// (ADR 0075).
pub use achart_host::{ModuleDigest, PaletteStorage, PluginPalette, palette};
pub use frames::{DAY, HOUR, exact_text, frames, sessions_on};
pub use replay::{replay, replay_bytes, replay_file, replay_with};

use crate::WasmtimePlugin;
/// Hot reload (ADR 0034): [`reload`] builds a plugin's nodes again from a new module, and
/// [`ReloadError`] says which node it couldn't build.
pub use achart_host::{ReloadError, reload};

use crate::WasmtimeRuntime;

/// A description for a node the harness builds itself. Nothing builds it again from this.
fn described(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

/// The target that plugins are built for.
const TARGET: &str = "wasm32-unknown-unknown";

/// The Cargo profile [`build`] defines via `--config` for test plugins, so neither this
/// workspace nor downstream ones need a `[profile.test-plugin]` table in `Cargo.toml`.
const TEST_PLUGIN_PROFILE: &str = "test-plugin";
const TEST_PLUGIN_PROFILE_CONFIG: [&str; 5] = [
    "profile.test-plugin.inherits=\"dev\"",
    "profile.test-plugin.opt-level=1",
    "profile.test-plugin.debug=0",
    "profile.test-plugin.incremental=false",
    "profile.test-plugin.strip=\"symbols\"",
];

/// Fuel for instantiating the plugin, which runs its start function, if it has one, before the
/// node sets the fuel for each request.
const START_FUEL: u64 = 1_000_000;

/// The seed of both graphs in [`compare`].
const SEED: u64 = 7;

/// The quota of each plugin's store in a [`TestHost`]: 1 MiB.
pub const TEST_STORAGE_QUOTA: usize = 1 << 20;

/// Builds the calling crate for wasm32 and returns its module.
///
/// `build_plugin!("package")` builds that package of the workspace instead. See
/// [`build`](crate::testing::build).
#[macro_export]
macro_rules! build_plugin {
    () => {
        $crate::build_plugin!(env!("CARGO_PKG_NAME"))
    };
    ($package:expr) => {
        $crate::testing::build(env!("CARGO"), env!("CARGO_MANIFEST_DIR"), $package)
    };
}

/// Builds `package` for `wasm32-unknown-unknown` and returns its module.
///
/// `dir` is any directory in the package's workspace, and `cargo` is the cargo to run. Each
/// package is built once per test run, with the `test-plugin` profile (inheriting `dev` with
/// debug assertions on, `opt-level = 1`, no debug info or incremental cache, and stripped
/// symbols). The module is found by the package's name, so its library must not set `[lib] name`.
///
/// The build goes to `target/test-plugins` in the workspace, because the `cargo test` running
/// the tests holds the lock on the workspace's own target directory.
///
/// # Errors
///
/// If cargo can't be run, the build fails (cargo's output says why), or the module can't be
/// read.
pub fn build(cargo: &str, dir: &str, package: &str) -> Result<Vec<u8>, String> {
    static BUILT: Mutex<BTreeMap<String, Vec<u8>>> = Mutex::new(BTreeMap::new());
    // Held through the build, so tests that need the same plugin wait for it instead of
    // building it twice. A poisoned lock is still fine to use: the map only gets an entry
    // once a build succeeds.
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(wasm) = built.get(package) {
        return Ok(wasm.clone());
    }
    let target_dir = workspace_dir(cargo, dir)?.join("target/test-plugins");
    let mut command = Command::new(cargo);
    command.args([
        "build",
        "--locked",
        "--profile",
        TEST_PLUGIN_PROFILE,
        "--target",
        TARGET,
        "-p",
        package,
    ]);
    for entry in TEST_PLUGIN_PROFILE_CONFIG {
        command.args(["--config", entry]);
    }
    // `CARGO_INCREMENTAL=1` in the environment (such as CI's mutants job) overrides the profile's
    // `incremental = false`, so clear it for the plugin build.
    let status = command
        .arg("--target-dir")
        .arg(&target_dir)
        .env("CARGO_INCREMENTAL", "0")
        .current_dir(dir)
        .status()
        .map_err(|error| format!("couldn't run cargo: {error}"))?;
    if !status.success() {
        return Err(format!(
            "building `{package}` for {TARGET} failed; see cargo's output above"
        ));
    }
    let file = format!(
        "{TARGET}/{TEST_PLUGIN_PROFILE}/{}.wasm",
        package.replace('-', "_")
    );
    let wasm = fs::read(target_dir.join(&file))
        .map_err(|error| format!("couldn't read {file}: {error}"))?;
    built.insert(package.into(), wasm.clone());
    Ok(wasm)
}

/// Key signing the module cache shared by test runs. The cache sits under
/// `target/test-wasm-cache` and is discarded on `cargo clean`.
const TEST_CACHE_KEY: [u8; 32] = *b"achart-host-wasmtime-test-cache!";

/// A [`WasmtimeRuntime`] backed by a shared module cache under the workspace's
/// `target/test-wasm-cache`, falling back to [`WasmtimeRuntime::new`] if the cache folder
/// can't be opened. Each call returns its own engine so epoch ticks in one test never affect
/// another, while compiled modules are reused across tests and across mutants in a
/// `cargo mutants` run (ADR 0071).
///
/// # Errors
///
/// If wasmtime can't set up a compiler for this machine.
pub fn cached_runtime() -> Result<WasmtimeRuntime, PluginError> {
    let folder = test_cache_dir();
    match folder.and_then(|dir| WasmtimeRuntime::with_cache(dir, &TEST_CACHE_KEY).ok()) {
        Some(runtime) => Ok(runtime),
        None => WasmtimeRuntime::new(),
    }
}

/// The workspace's `target/test-wasm-cache` folder, resolved once per process.
fn test_cache_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        workspace_dir(env!("CARGO"), env!("CARGO_MANIFEST_DIR"))
            .ok()
            .map(|root| root.join("target").join("test-wasm-cache"))
    })
    .as_deref()
}

/// The root of the workspace that `dir` belongs to.
fn workspace_dir(cargo: &str, dir: &str) -> Result<PathBuf, String> {
    let output = Command::new(cargo)
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .current_dir(dir)
        .output()
        .map_err(|error| format!("couldn't run cargo: {error}"))?;
    let not_found = || format!("couldn't find the workspace around {dir}");
    if !output.status.success() {
        return Err(not_found());
    }
    let manifest = String::from_utf8(output.stdout).map_err(|_not_utf8| not_found())?;
    let dir = Path::new(manifest.trim()).parent().ok_or_else(not_found)?;
    Ok(dir.to_path_buf())
}

/// The plugin `wasm` as a graph node, set up with `settings`. Each request gets `fuel`, and
/// the plugin may use up to 64 MiB of memory. The host answers its host calls as an app's
/// would, in a [`TestHost`] of its own, so its log lines and what it stores are dropped with it,
/// and its HTTP requests fail.
///
/// The harness reads the plugin's manifest first, as a host does (ADR 0012), and grants the
/// plugin every permission it asks for. If the plugin declares a settings schema, the harness
/// checks `settings` against it before it starts the plugin (ADR 0040). It installs the
/// plugin's services on the host's bus, as an app does when it loads a plugin, without
/// refusing a plugin whose needs no plugin meets yet (ADR 0046), and its commands (ADR 0052).
///
/// # Errors
///
/// If the manifest is missing, invalid or has neither the compute nor the sink role, if the
/// settings schema, the services or the commands are invalid, if the settings don't fit the
/// schema, if wasmtime can't load or start the module, or if the plugin's Init fails.
pub fn plugin_node(wasm: &[u8], settings: &[u8], fuel: u64) -> Result<Box<dyn Node>, NodeError> {
    plugin_node_in(&TestHost::default(), wasm, settings, fuel).map(|(node, _link)| node)
}

/// What the host keeps for the plugins a test runs: their log, their stores, the responses to
/// their HTTP requests, and the user's secrets. Clones share them all, so a test keeps one clone
/// to look at them and can run several nodes in one host.
#[derive(Clone, Debug)]
pub struct TestHost {
    /// The log lines of every node run in this host.
    pub logs: Logs,
    /// Each plugin's store, at most [`TEST_STORAGE_QUOTA`] bytes.
    pub storage: Rc<RefCell<MemoryStorage>>,
    /// The store of each plugin's catalog, apart from its nodes', at most
    /// [`TEST_STORAGE_QUOTA`] bytes (ADR 0067).
    pub catalog_storage: Rc<RefCell<MemoryStorage>>,
    /// The store of each plugin's palette instance, apart from its nodes' and its catalog's,
    /// cleared when the plugin's module changes, at most [`TEST_STORAGE_QUOTA`] bytes
    /// (ADR 0075).
    pub palette_storage: Rc<RefCell<PaletteStorage<MemoryStorage>>>,
    /// The responses to HTTP requests, which the test sets, and the requests the plugins sent.
    /// A request to a URL without a response fails. It also keeps the connections the plugins
    /// open, whose events the test reports.
    pub net: Rc<RefCell<CannedNet>>,
    /// The secrets the plugins may use, which a test sets before it runs them, as in
    /// `TestHost { secrets: Rc::new(secrets), ..TestHost::default() }`.
    pub secrets: Rc<CannedSecrets>,
    /// The bus the plugins publish and subscribe on, and call each other's services over. A
    /// test that runs the nodes in a graph calls [`Bus::deliver`] after each step, as an app
    /// does.
    pub bus: Bus,
    /// The permissions the user approved, or `None` to approve every one a plugin asks for.
    /// A plugin that asks for `user-hosts` gets the hosts of a `net` approval here.
    pub approved: Option<Vec<Permission>>,
    /// The clipboard a panel's copies go to, so a test never touches the machine's (ADR 0009).
    pub clipboard: Rc<RefCell<MemoryClipboard>>,
    /// The names the nodes claimed, which [`settle_claims`](Self::settle_claims) answers.
    pub claims: Rc<RefCell<Claims<()>>>,
    /// The names that another process holds, each with the id of its plugin. A node that claims
    /// one gets `false` until the test removes it.
    pub claimed_elsewhere: Rc<RefCell<BTreeSet<(String, String)>>>,
}

impl TestHost {
    /// Answers the names that `nodes` claimed, as an app does before and after each step. `nodes`
    /// are those in the graph, each with its link. A test that runs one node without a graph
    /// passes it as `NodeId::from_index(0)`.
    pub fn settle_claims<'a>(&self, nodes: impl IntoIterator<Item = (NodeId, &'a NodeLink)>) {
        let elsewhere = self.claimed_elsewhere.borrow();
        self.claims.borrow_mut().settle(nodes, |plugin, name, _| {
            let key = (plugin.to_owned(), name.to_owned());
            Ok((!elsewhere.contains(&key)).then_some(()))
        });
    }
}

impl Default for TestHost {
    fn default() -> Self {
        Self {
            logs: Logs::new(),
            storage: Rc::new(RefCell::new(MemoryStorage::new(TEST_STORAGE_QUOTA))),
            catalog_storage: Rc::new(RefCell::new(MemoryStorage::new(TEST_STORAGE_QUOTA))),
            palette_storage: Rc::new(RefCell::new(PaletteStorage::new(MemoryStorage::new(
                TEST_STORAGE_QUOTA,
            )))),
            net: Rc::new(RefCell::new(CannedNet::new())),
            secrets: Rc::new(CannedSecrets::new()),
            bus: Bus::new(),
            approved: None,
            clipboard: Rc::default(),
            claims: Rc::default(),
            claimed_elsewhere: Rc::default(),
        }
    }
}

/// [`plugin_node`], run in `host`, and the node's link, which says when the results of its
/// storage and HTTP calls wait for it. The host's store and network finish each call at once, so
/// a test that runs the node in a graph wakes it after each step where
/// [`link.has_results()`](NodeLink::has_results), as an app does. The names the node claims wait
/// for [`TestHost::settle_claims`].
///
/// # Errors
///
/// As [`plugin_node`].
pub fn plugin_node_in(
    host: &TestHost,
    wasm: &[u8],
    settings: &[u8],
    fuel: u64,
) -> Result<(Box<dyn Node>, NodeLink), NodeError> {
    let manifest = read_manifest(wasm).map_err(|error| node_error(&error))?;
    if let Some(schema) = read_settings_schema(wasm).map_err(|error| node_error(&error))? {
        check_settings_for(&schema, settings, Some(&manifest.id))?;
    }
    let role = [Role::Compute, Role::Sink]
        .into_iter()
        .find(|role| manifest.roles.contains(role))
        .ok_or_else(|| NodeError {
            message: if manifest.roles.contains(&Role::Tool) {
                format!(
                    "`{}` is a tool plugin; run it with `plugin_tool`",
                    manifest.id
                )
            } else if manifest.roles.contains(&Role::Series) {
                format!(
                    "`{}` is a series plugin; run it with `plugin_series`",
                    manifest.id
                )
            } else if manifest.roles.contains(&Role::Panel) {
                format!(
                    "`{}` is a panel plugin; run it with `plugin_panel_in`",
                    manifest.id
                )
            } else if manifest.roles.contains(&Role::Shell) {
                format!(
                    "`{}` is a shell plugin; run it with `plugin_shell_in`",
                    manifest.id
                )
            } else {
                format!("`{}` is neither a compute nor a sink plugin", manifest.id)
            },
        })?;
    let services = read_services(wasm).map_err(|error| node_error(&error))?;
    // A test asks the bus about unmet needs when it wants to know.
    let _unmet = host.bus.install_services(&manifest.id, services.clone());
    let commands = read_commands(wasm).map_err(|error| node_error(&error))?;
    host.bus.install_commands(&manifest.id, commands.clone());
    let approved = host.approved.as_ref().unwrap_or(&manifest.permissions);
    let grants = Grants::new(&manifest, approved);
    let services = HostServices::new(host.logs.clone(), grants)
        .with_storage(
            &manifest.id,
            Rc::<RefCell<MemoryStorage>>::clone(&host.storage),
        )
        .with_claims()
        .with_net(&manifest.id, Rc::<RefCell<CannedNet>>::clone(&host.net))
        .with_secrets(Rc::<CannedSecrets>::clone(&host.secrets))
        .with_bus(host.bus.clone())
        .with_services(&manifest.id, services)
        .with_commands(&manifest.id, commands);
    node_without_manifest(wasm, role, settings, fuel, services)
}

/// A panel plugin on wasmtime, as [`plugin_panel_in`] starts it: its node and its panel, which
/// share one instance, and the node's link.
///
/// A test of a panel that requests orders (ADR 0105) does the part of the app: it connects the
/// panel, says that the user meant the press, takes the order and answers it. The test host has no
/// broker, so nothing is sent.
///
/// ```no_run
/// use std::rc::Rc;
///
/// use achart_host_wasmtime::testing::{Measure, TestHost, plugin_panel_in};
/// use achart_sdk::core::{Context, Node as _, Rng, Timestamp};
/// use achart_sdk::host::order::{OrderName, OrderNews, OrderRequest};
/// use achart_sdk::panel::Event;
///
/// /// Presses `close`, the button of the plugin `wasm` that closes the position.
/// fn closes(wasm: &[u8], settings: &[u8], measure: Rc<dyn Measure>, close: Event) {
///     let host = TestHost::default();
///     let mut test = plugin_panel_in(&host, wasm, settings, 1_000_000_000, measure).unwrap();
///     assert!(test.panel.connect_orders(1), "it had no broker");
///
///     test.panel.let_next_input_order();
///     test.panel.input(close).unwrap();
///     let order = test.panel.take_orders().pop().unwrap();
///     assert_eq!(order.request, OrderRequest::Close);
///
///     let time = Timestamp(0);
///     let name = OrderName { strategy: false, time, id: 0 };
///     order.reply.tell(OrderNews::Sent(name));
///     order.reply.tell(OrderNews::Answered(name));
///     // The plugin hears both in the next update of its node.
///     let mut rng = Rng::new(1);
///     test.node.update(&mut Context::new(time, &mut rng, true), &[]).unwrap();
/// }
/// ```
#[derive(Debug)]
pub struct TestPanel {
    /// The panel's node, which a test updates as a graph would, or puts in a graph.
    pub node: PluginNode<SharedPlugin<WasmtimePlugin<HostServices>>>,
    /// The panel's side between steps: Theme, View, Input and App data.
    pub panel: PluginPanel<WasmtimePlugin<HostServices>>,
    /// The node's link, which says when the results of its host calls wait for it.
    pub link: NodeLink,
}

/// Starts the panel plugin `wasm` with `settings` in `host`, as an app does when the user opens
/// it, giving each request and each panel message `fuel`, and measuring its text with
/// `measure` (ADR 0063).
///
/// The harness reads the manifest and checks the settings as [`plugin_node_in`] does, and gives
/// the plugin the permissions the host approves, the host's store, network, secrets, bus and
/// clipboard, and its services and commands. Its Views get no deadline, so a test never depends
/// on the machine's speed. The panel may request orders as in an app, and [`TestPanel`] shows how a
/// test takes and answers them.
///
/// # Errors
///
/// As [`plugin_node`], and a plugin without the `panel` role.
pub fn plugin_panel_in(
    host: &TestHost,
    wasm: &[u8],
    settings: &[u8],
    fuel: u64,
    measure: Rc<dyn Measure>,
) -> Result<TestPanel, NodeError> {
    let manifest = read_manifest(wasm).map_err(|error| node_error(&error))?;
    if !manifest.roles.contains(&Role::Panel) {
        return Err(NodeError {
            message: format!("`{}` isn't a panel plugin", manifest.id),
        });
    }
    if let Some(schema) = read_settings_schema(wasm).map_err(|error| node_error(&error))? {
        check_settings_for(&schema, settings, Some(&manifest.id))?;
    }
    let services = read_services(wasm).map_err(|error| node_error(&error))?;
    let _unmet = host.bus.install_services(&manifest.id, services.clone());
    let commands = read_commands(wasm).map_err(|error| node_error(&error))?;
    host.bus.install_commands(&manifest.id, commands.clone());
    let approved = host.approved.as_ref().unwrap_or(&manifest.permissions);
    let services = HostServices::new(host.logs.clone(), Grants::new(&manifest, approved))
        .with_storage(
            &manifest.id,
            Rc::<RefCell<MemoryStorage>>::clone(&host.storage),
        )
        .with_claims()
        .with_net(&manifest.id, Rc::<RefCell<CannedNet>>::clone(&host.net))
        .with_secrets(Rc::<CannedSecrets>::clone(&host.secrets))
        .with_bus(host.bus.clone())
        .with_services(&manifest.id, services)
        .with_commands(&manifest.id, commands)
        .with_measure(measure)
        .with_clipboard(Rc::<RefCell<MemoryClipboard>>::clone(&host.clipboard))
        .with_orders_from_panels();
    let runtime = cached_runtime().map_err(|error| node_error(&error))?;
    let module = runtime.load(wasm).map_err(|error| node_error(&error))?;
    let link = services.link();
    let plugin = runtime
        .instantiate(&module, start_limits(), services)
        .map_err(|error| node_error(&error))?;
    let shared = SharedPlugin::new(plugin);
    let node = PluginNode::new(shared.clone(), Role::Panel, settings, fuel, link.clone())?;
    let panel = PluginPanel::new(shared, link.clone(), fuel);
    Ok(TestPanel { node, panel, link })
}

/// A shell plugin on wasmtime, as [`plugin_shell_in`] starts it.
pub type TestShell = PluginShell<WasmtimePlugin<HostServices>>;

/// Loads the shell plugin `wasm` in `host`, as an app does when the user picks it, giving each
/// message `fuel`, measuring its text with `measure`, and passing its calls to `actions`
/// (ADR 0064). The test then sends it Start, Theme and Installed, as an app does, and Views,
/// Inputs, Commands and Saves.
///
/// The harness reads the manifest, which refuses a shell that asks for a permission, and the
/// services, which refuse one that provides or needs any. The shell gets no grants, and logs
/// into the host's log. Its Views get no deadline, so a test never depends on the machine's
/// speed.
///
/// # Errors
///
/// If the manifest or the services can't be read or are refused, the plugin lacks the `shell`
/// role, or wasmtime can't load or start the module.
pub fn plugin_shell_in(
    host: &TestHost,
    wasm: &[u8],
    fuel: u64,
    measure: Rc<dyn Measure>,
    actions: Rc<RefCell<dyn ShellActions>>,
) -> Result<TestShell, String> {
    let manifest = read_manifest(wasm).map_err(|error| error.to_string())?;
    if !manifest.roles.contains(&Role::Shell) {
        return Err(format!("`{}` isn't a shell plugin", manifest.id));
    }
    let _none = read_services(wasm).map_err(|error| error.to_string())?;
    let services = HostServices::new(host.logs.clone(), Grants::new(&manifest, &[]))
        .with_measure(measure)
        .with_shell(actions);
    let runtime = cached_runtime().map_err(|error| error.to_string())?;
    let module = runtime.load(wasm).map_err(|error| error.to_string())?;
    let link = services.link();
    let plugin = runtime
        .instantiate(&module, start_limits(), services)
        .map_err(|error| error.to_string())?;
    Ok(PluginShell::new(plugin, link, fuel))
}

/// A source's catalog on wasmtime, as [`plugin_catalog_in`] opens it.
pub type TestCatalog = PluginCatalog<WasmtimePlugin<HostServices>>;

/// Opens the catalog of the source plugin `wasm` with `settings` in `host`, as an app does when
/// its picker opens on the source (ADR 0067), giving each request `fuel`. Its updates draw from
/// a generator seeded with `seed`.
///
/// The harness reads the manifest and checks the settings as [`plugin_node_in`] does, and
/// installs the plugin's services on the host's bus. The catalog gets the permissions the host
/// approves, the host's network, secrets and bus, and the plugin's store in
/// [`catalog_storage`](TestHost::catalog_storage), but no commands. A test sends it requests
/// with [`Bus::call_catalog`], and after each delivery updates it at a step time of its choice
/// while [`PluginCatalog::has_work`], as an app does.
///
/// # Errors
///
/// As [`plugin_node`], and what [`PluginCatalog::open`] reports, such as a plugin whose node
/// has inputs or one without a catalog.
pub fn plugin_catalog_in(
    host: &TestHost,
    wasm: &[u8],
    settings: &[u8],
    fuel: u64,
    seed: u64,
) -> Result<TestCatalog, NodeError> {
    let manifest = read_manifest(wasm).map_err(|error| node_error(&error))?;
    if let Some(schema) = read_settings_schema(wasm).map_err(|error| node_error(&error))? {
        check_settings_for(&schema, settings, Some(&manifest.id))?;
    }
    let services = read_services(wasm).map_err(|error| node_error(&error))?;
    let _unmet = host.bus.install_services(&manifest.id, services.clone());
    let approved = host.approved.as_ref().unwrap_or(&manifest.permissions);
    let services = HostServices::new(host.logs.clone(), Grants::new(&manifest, approved))
        .with_storage(
            &manifest.id,
            Rc::<RefCell<MemoryStorage>>::clone(&host.catalog_storage),
        )
        .with_net(&manifest.id, Rc::<RefCell<CannedNet>>::clone(&host.net))
        .with_secrets(Rc::<CannedSecrets>::clone(&host.secrets))
        .with_bus(host.bus.clone())
        .with_services(&manifest.id, services)
        .for_catalog();
    let runtime = cached_runtime().map_err(|error| node_error(&error))?;
    let module = runtime.load(wasm).map_err(|error| node_error(&error))?;
    let link = services.link();
    let plugin = runtime
        .instantiate(&module, start_limits(), services)
        .map_err(|error| node_error(&error))?;
    PluginCatalog::open(plugin, settings, fuel, seed, link)
}

/// A palette provider on wasmtime, as [`plugin_palette_in`] opens it.
pub type TestPalette = PluginPalette<WasmtimePlugin<HostServices>>;

/// Opens the palette instance of the plugin `wasm` with `settings` in `host`, as an app does
/// when the command palette opens (ADR 0075), giving each request `fuel`. Its updates draw
/// from a generator seeded with `seed`.
///
/// The harness reads the manifest and checks the settings as [`plugin_node_in`] does, checks
/// that the plugin provides `palette.search` in `^0.1` or `palette.ask` in `^0.2`, installs its
/// services on the host's bus, and binds its store in
/// [`palette_storage`](TestHost::palette_storage) to the module's [`ModuleDigest`], clearing it
/// if the module changed. The instance gets the permissions the host approves (without `bus`,
/// `clipboard`, `files: pick` and `read-graph`), the host's network, secrets and bus, and no
/// commands. A test sends it requests with
/// [`Bus::call_palette`], and after each delivery updates it at a step time of its choice
/// while [`PluginPalette::has_work`], as an app does.
///
/// # Errors
///
/// As [`plugin_node`], that the plugin provides no supported `palette.search` or `palette.ask`
/// contract, that clearing its palette store fails, and what [`PluginPalette::open`] reports,
/// such as an instance that declares ports.
pub fn plugin_palette_in(
    host: &TestHost,
    wasm: &[u8],
    settings: &[u8],
    fuel: u64,
    seed: u64,
) -> Result<TestPalette, NodeError> {
    let manifest = read_manifest(wasm).map_err(|error| node_error(&error))?;
    if let Some(schema) = read_settings_schema(wasm).map_err(|error| node_error(&error))? {
        check_settings_for(&schema, settings, Some(&manifest.id))?;
    }
    let services = read_services(wasm).map_err(|error| node_error(&error))?;
    check_palette_services(&manifest.id, &services)?;
    let _unmet = host.bus.install_services(&manifest.id, services.clone());
    let approved = host.approved.as_ref().unwrap_or(&manifest.permissions);
    let _cleared = host
        .palette_storage
        .borrow_mut()
        .bind_module(&manifest.id, ModuleDigest::of(wasm))
        .map_err(|error| NodeError {
            message: error.message,
        })?;
    let services = HostServices::new(host.logs.clone(), Grants::new(&manifest, approved))
        .with_storage(
            &manifest.id,
            Rc::<RefCell<PaletteStorage<MemoryStorage>>>::clone(&host.palette_storage),
        )
        .with_net(&manifest.id, Rc::<RefCell<CannedNet>>::clone(&host.net))
        .with_secrets(Rc::<CannedSecrets>::clone(&host.secrets))
        .with_bus(host.bus.clone())
        .with_services(&manifest.id, services)
        .for_palette();
    let runtime = cached_runtime().map_err(|error| node_error(&error))?;
    let module = runtime.load(wasm).map_err(|error| node_error(&error))?;
    let link = services.link();
    let plugin = runtime
        .instantiate(&module, start_limits(), services)
        .map_err(|error| node_error(&error))?;
    PluginPalette::open(plugin, settings, fuel, seed, link)
}

fn check_palette_services(plugin: &str, services: &achart_host::Services) -> Result<(), NodeError> {
    let search = services.provided(palette::SEARCH_SERVICE);
    let ask = services.provided(palette::ASK_SERVICE);
    if search.is_none() && ask.is_none() {
        return Err(NodeError {
            message: format!(
                "`{plugin}` provides neither `{}` nor `{}`",
                palette::SEARCH_SERVICE,
                palette::ASK_SERVICE,
            ),
        });
    }
    // Below 1.0 the minor version counts as the major (ADR 0046): search takes `^0.1` and ask
    // `^0.2`, since the plugin command step (#512).
    let supported = |ours: &str, version: achart_host::Version| {
        achart_host::Version::parse(ours)
            .is_some_and(|ours| version.major == ours.major && version.minor == ours.minor)
    };
    if search.is_some_and(|version| supported(palette::SEARCH_VERSION, version))
        || ask.is_some_and(|version| supported(palette::ASK_VERSION, version))
    {
        return Ok(());
    }
    Err(NodeError {
        message: format!(
            "`{plugin}` provides no supported version of `{}` (expected ^0.1) or `{}` (expected \
             ^0.2)",
            palette::SEARCH_SERVICE,
            palette::ASK_SERVICE,
        ),
    })
}

/// [`plugin_node`] without reading the manifest, answering host calls with `services`. Tests
/// whose modules are written in the text format, and so have no manifest, call it directly.
fn node_without_manifest(
    wasm: &[u8],
    role: Role,
    settings: &[u8],
    fuel: u64,
    services: HostServices,
) -> Result<(Box<dyn Node>, NodeLink), NodeError> {
    let runtime = cached_runtime().map_err(|error| node_error(&error))?;
    let module = runtime.load(wasm).map_err(|error| node_error(&error))?;
    let link = services.link();
    let plugin = runtime
        .instantiate(&module, start_limits(), services)
        .map_err(|error| node_error(&error))?;
    let node = PluginNode::new(plugin, role, settings, fuel, link.clone())?;
    Ok((Box::new(node), link))
}

/// Runs the tool plugin in `wasm` as a [`PluginTool`] whose kind is the plugin's id, giving each
/// call `fuel`. Its host calls are answered with nothing granted, since a tool asks for no
/// permissions.
///
/// # Errors
///
/// If the manifest can't be read or lacks the `tool` role, or the module can't be loaded or
/// started.
pub fn plugin_tool(
    wasm: &[u8],
    fuel: u64,
) -> Result<PluginTool<WasmtimePlugin<HostServices>>, String> {
    let manifest = read_manifest(wasm).map_err(|error| error.to_string())?;
    if !manifest.roles.contains(&Role::Tool) {
        return Err(format!("`{}` isn't a tool plugin", manifest.id));
    }
    let services = HostServices::new(Logs::new(), Grants::new(&manifest, &[]));
    let runtime = cached_runtime().map_err(|error| error.to_string())?;
    let module = runtime.load(wasm).map_err(|error| error.to_string())?;
    let plugin = runtime
        .instantiate(&module, start_limits(), services)
        .map_err(|error| error.to_string())?;
    Ok(PluginTool::new(plugin, manifest.id, fuel))
}

/// Runs the series plugin in `wasm` as a [`PluginSeries`] whose kind is the plugin's id, giving
/// each call `fuel`. Its host calls are refused, as an app refuses them.
///
/// # Errors
///
/// If the manifest can't be read or lacks the `series` role, or the module can't be loaded or
/// started.
pub fn plugin_series(
    wasm: &[u8],
    fuel: u64,
) -> Result<PluginSeries<WasmtimePlugin<NoHostCalls>>, String> {
    let manifest = read_manifest(wasm).map_err(|error| error.to_string())?;
    if !manifest.roles.contains(&Role::Series) {
        return Err(format!("`{}` isn't a series plugin", manifest.id));
    }
    let runtime = cached_runtime().map_err(|error| error.to_string())?;
    let module = runtime.load(wasm).map_err(|error| error.to_string())?;
    PluginSeries::start(&runtime, &module, manifest.id, fuel).map_err(|error| error.to_string())
}

/// The limits a plugin starts with: [`START_FUEL`] for its start function, and 64 MiB of memory.
fn start_limits() -> Limits {
    Limits {
        fuel: START_FUEL,
        memory_bytes: 64 << 20,
        deadline_ticks: None,
    }
}

fn node_error(error: &PluginError) -> NodeError {
    NodeError {
        message: error.to_string(),
    }
}

/// Runs `native` and `plugin` in two graphs built alike and checks after every step that their
/// outputs are the same to the bit.
///
/// Step `i` sends the changes in `steps[i][port]` to each input port. A node without inputs is
/// woken each step instead, so `steps` then holds an empty list per step. The first reset on
/// each input sets the schema its source declares, so later resets must keep that shape. Both
/// graphs have the same seed, so the two nodes draw the same random numbers.
///
/// Returns the native node's outputs after the last step, so the test can check that they hold
/// what it expects. Two nodes that output nothing agree, too.
///
/// # Errors
///
/// If the nodes' ports differ, a step doesn't have one list of changes per input, a step
/// fails, or the outputs differ. The error says which.
pub fn compare(
    native: Box<dyn Node>,
    plugin: Box<dyn Node>,
    steps: &[Vec<Vec<Change>>],
) -> Result<Vec<Option<Dataset>>, String> {
    let inputs = native.inputs();
    if plugin.inputs() != inputs || plugin.outputs() != native.outputs() {
        return Err(format!(
            "the plugin's ports differ from the native node's\nnative: {:?} -> {:?}\nplugin: {:?} -> {:?}",
            inputs,
            native.outputs(),
            plugin.inputs(),
            plugin.outputs()
        ));
    }
    let wrong_length = steps
        .iter()
        .enumerate()
        .find(|(_, changes)| changes.len() != inputs.len());
    if let Some((step, changes)) = wrong_length {
        return Err(format!(
            "step {step} has changes for {} inputs, but the node has {}",
            changes.len(),
            inputs.len()
        ));
    }
    let mut native = TestGraph::new(native, steps)?;
    let mut plugin = TestGraph::new(plugin, steps)?;
    // The clock ticks once per step, so `now` counts the steps, as an `i64`.
    for (step, now) in (0..steps.len()).zip(0..) {
        native
            .step(Timestamp(now))
            .map_err(|error| format!("step {step}: the native node failed: {error}"))?;
        plugin
            .step(Timestamp(now))
            .map_err(|error| format!("step {step}: the plugin failed: {error}"))?;
        // The sources are the same in both graphs, so the hashes differ only if the nodes'
        // outputs do. The hash tells `-0.0` from `0.0`, which `==` doesn't.
        if plugin.graph.outputs_hash() != native.graph.outputs_hash() {
            return Err(format!(
                "step {step}: the outputs differ\nnative: {:?}\nplugin: {:?}",
                native.outputs(),
                plugin.outputs()
            ));
        }
    }
    Ok(native
        .outputs()
        .into_iter()
        .map(Option::<&_>::cloned)
        .collect())
}

/// A graph that runs one node, with a source feeding each of its inputs.
struct TestGraph {
    graph: Graph,
    sources: Vec<NodeId>,
    node: NodeId,
    output_count: usize,
}

impl TestGraph {
    fn new(node: Box<dyn Node>, steps: &[Vec<Vec<Change>>]) -> Result<Self, String> {
        let inputs = node.inputs();
        let output_count = node.outputs().len();
        let mut graph = Graph::with_seed(SEED);
        let mut sources = Vec::with_capacity(inputs.len());
        for (port, required) in inputs.into_iter().enumerate() {
            let batches: VecDeque<_> = steps
                .iter()
                .map(|step| step.get(port).cloned().unwrap_or_default())
                .collect();
            let schema = declared_schema(&batches, required);
            sources.push(graph.add_node(Box::new(Script { schema, batches }), described("source")));
        }
        let node = graph.add_node(node, described("tested"));
        for (port, source) in sources.iter().enumerate() {
            graph
                .connect(source.output(0), node.input(port))
                .map_err(|error| format!("input {port}: {error}"))?;
        }
        Ok(Self {
            graph,
            sources,
            node,
            output_count,
        })
    }

    /// Wakes the sources, or the node if it has none, and runs one step.
    fn step(&mut self, now: Timestamp) -> Result<(), String> {
        if self.sources.is_empty() {
            self.graph.wake(self.node);
        }
        for &source in &self.sources {
            self.graph.wake(source);
        }
        self.graph.step(now).map_err(|errors| {
            errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        })
    }

    /// The node's output datasets.
    fn outputs(&self) -> Vec<Option<&Dataset>> {
        (0..self.output_count)
            .map(|port| self.graph.output(self.node.output(port)))
            .collect()
    }
}

/// The schema a source declares: that of its first reset, which may have more columns than
/// the node requires, or `required` if it never resets.
fn declared_schema(batches: &VecDeque<Vec<Change>>, required: Schema) -> Schema {
    let first_reset = batches.iter().flatten().find_map(|change| match change {
        Change::Reset(dataset) => Some(dataset.schema()),
        Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
    });
    first_reset.unwrap_or(required)
}

/// A source that sends the next batch of changes each time it updates.
#[derive(Debug)]
struct Script {
    schema: Schema,
    batches: VecDeque<Vec<Change>>,
}

impl Node for Script {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn update(
        &mut self,
        _: &mut Context<'_>,
        _: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.batches.pop_front().unwrap_or_default()])
    }
}

#[cfg(test)]
mod palette_tests;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod update_again_tests;
