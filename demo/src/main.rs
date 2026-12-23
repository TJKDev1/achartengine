//! A random walk and its moving average, both plugins, on a chart of line series with the walk's
//! volume in a pane under them.
//!
//! Usage: `achart-demo [--install <plugin.wasm>] [--shell <shell.wasm>] [plugin folder]
//! [data folder] [cache folder]`.
//! The plugin folder holds the wasm32 builds of `achart-test-plugin-random-walk` and
//! `achart-plugin-sma`, and defaults to `target/wasm32-unknown-unknown/release`; `demo/run.sh`
//! builds them and starts the demo. The data folder, `target/demo-data` by default, is a
//! workspace: Ctrl+S saves the graph and the windows there, Primary+Shift+O opens another
//! workspace folder and Primary+Shift+S saves into a chosen folder, and the demo opens the data
//! folder on start if it was saved before. Plugins keep their stores in it. A chart that showed every bar does
//! so again, and one the user moved comes back with its range. The walk dates each bar at the
//! time it makes it, so that range holds the earlier run's bars, and Home shows this run's.
//!
//! The cache folder, `target/demo-cache` by default, keeps the plugins' compiled modules, so a
//! second start doesn't compile them again (ADR 0071). It is apart from the data folder, since
//! a workspace may be copied to another machine and compiled code is only good on this one.
//!
//! With `--install`, the demo shows the permission prompt for the plugin over every window, and
//! installs it into `installed/` under the data folder if you approve it. E opens the moving
//! average's settings form over the window, where you edit its settings in any layer of its
//! stack.
//!
//! With `--shell`, a shell plugin arranges every window (ADR 0064). The save chord, which the
//! host keeps, runs first; then the shell gets the pointer and the keys, as the host routes
//! them, and the demo's keymap only the keys nothing used, which may run the shell's own
//! commands. Shell host calls act on the demo's windows and host.
//!
//! The walk makes a bar every quarter second. Drag to pan, turn the wheel to zoom, and press Home
//! to see every bar again. N opens another window on the same graph, and M moves the chart last
//! clicked into another window, beside its charts. Every chart is in one link group, so the
//! crosshair of one shows in all of them. The windows follow the system's mode until you press T,
//! which switches every window between light and dark mode. The choice is kept in
//! `preferences.toml` in the data folder, which also holds the settings a new node of each plugin
//! starts with, such as the moving average's period, and the user's changes to the keybindings. A
//! key that a plugin binds to one of its commands runs it. The `theme` and `overlays` settings name
//! theme files in a `themes` folder beside it, and `theme.toml` there holds the user's changes to
//! the theme.

use achart_host::settings_schema::ToSchema;
use std::error::Error;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use achart_chart::{ChartView, DRAW_BUDGET_NANOS};
use achart_core::{AxisId, NodeId, PaneId, Placement, Series, Timestamp};
use achart_desktop::{
    APPEARANCE, Appearance, Beside, ChartWindow, CommandRef, CommandRun, Cursor, Decision,
    DesktopError, DialogId, FileStorage, FolderAnswer, FolderPurpose, FolderRequest, FormContext,
    FormEdit, Host, Keymap, LayerTarget, LogicalSize, ModeSetting, MultiWindowApp, NewChart,
    PLUGINS_FOLDER, PermissionPrompt, PluginFile, PluginFolder, Preferences, SavedWindow,
    SettingsScreen, ShellEffect, Subject, TargetScope, TextArea, ThemeFiles, ThemeOptions,
    ThemeStack, WORKSPACE_FILE, WasmtimeRuntime, WindowFrame, WindowKey, WindowOptions, Windows,
    chord_from_text, monotonic_clock, run_windows, target_label,
};
use achart_draw::input::{Input, TextEvent};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Mode, Theme, WeightToken};
use achart_draw::{Command, Length, Paint, Point};
use achart_host::View;
use achart_host::settings_schema::{SettingsSchema, StaticSettingsSchema};
use achart_host::{Commands, Keybinding, SettingsCodec, read_manifest, read_settings_schema};
use achart_series::{Histogram, Line};
use achart_view::{Chart, ChartId, ChartRange, Direction, LinkGroup, PaneLayout, Place};

/// The random numbers the walk draws from. Any seed works.
const SEED: u64 = 7;
/// How many bytes each plugin may keep in its store: 1 MiB.
const STORE_QUOTA: usize = 1 << 20;
/// The folder in the demo's data, beside the workspace's plugin stores, that keeps the stores
/// of the sources' catalogs (ADR 0067).
const CATALOGS_FOLDER: &str = "catalogs";
/// How far the status line sits from the window's bottom left corner, in pixels.
const STATUS_MARGIN: f32 = 8.0;
/// The demo's own settings: the theme, its overlays and the mode.
const SETTINGS: StaticSettingsSchema = StaticSettingsSchema::new(&[APPEARANCE]);
/// The demo's command that switches between light and dark mode.
const TOGGLE_THEME: &str = "toggle-theme";
/// The demo's command that saves the graph and the windows as the workspace.
const SAVE: &str = "save";
/// The demo's command that picks a workspace folder to open.
const OPEN_WORKSPACE: &str = "open-workspace";
/// The demo's command that picks a folder to save the workspace into.
const SAVE_AS: &str = "save-as";
/// The demo's command that opens another window on the same graph.
const NEW_WINDOW: &str = "new-window";
/// The demo's command that moves the chart last clicked into another window.
const MOVE_CHART: &str = "move-chart";
/// The demo's command that opens the moving average's settings form.
const EDIT_SETTINGS: &str = "edit-settings";

/// The commands whose chords the host keeps: they run before a shell sees the key, and the
/// shell can't offer or run them (ADR 0064).
const RESERVED: &[&str] = &[SAVE];

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1).peekable();
    let install_path = install_arg(&mut args)?;
    let shell_path = shell_arg(&mut args)?;
    let plugins = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "target/wasm32-unknown-unknown/release".into()),
    );
    let data = PathBuf::from(args.next().unwrap_or_else(|| "target/demo-data".into()));
    let cache = PathBuf::from(args.next().unwrap_or_else(|| "target/demo-cache".into()));

    let mut host = open_host(&data, &cache)?;
    let opened = open_graph(&mut host, &plugins, &data)?;

    let mut windows = Windows::new(host.bus());
    let charts = Charts::new(&mut host, opened.walk, opened.sma)?;
    // The host reports a series whose Draw takes over 2 ms in 60 frames running.
    host.series_mut()
        .set_clock(monotonic_clock(), DRAW_BUDGET_NANOS);
    charts.restore(&mut host, &mut windows, &opened.saved)?;
    let installs = PluginFolder::new(data.join("installed"));
    let install = install_path
        .map(|path| Install::start(&installs, &path))
        .transpose()?;
    let commands = app_commands()?;
    // The shell's commands go on the bus as it loads, so the keymap binds their chords too.
    let shell = shell_path
        .map(|path| load_shell(&mut host, &path))
        .transpose()?;
    let preferences = held_preferences(&host)?;
    let (settings, appearance, theme_files, theme) = open_theme(preferences, &data, &mut windows);
    let keymap = Keymap::new(&commands, &host.bus().commands(), preferences.keys());
    if let Some(id) = shell {
        start_shell(&mut host, &id, &theme, (&commands, &keymap))?;
    }
    let options = WindowOptions {
        title: String::new(),
        step_every: Duration::from_millis(250),
        theme: theme.clone(),
        icon: None,
    };
    let demo = Demo {
        walk_plugin: opened.walk_plugin,
        sma_plugin: opened.sma_plugin,
        walk: opened.walk,
        sma: opened.sma,
        form: None,
        folder_dialog: None,
        windows,
        charts,
        data,
        keymap,
        settings,
        appearance,
        theme_files,
        theme,
        system_mode: SYSTEM_MODE_AT_START,
        installs,
        install,
        status: None,
    };
    run_windows(host, demo, options)?;
    Ok(())
}

/// A host keeping the plugins' stores in `data`, their catalogs' stores beside them, and their
/// compiled modules in `cache`. The host owns the preferences in `data`. If the cache can't be
/// set up, the demo says so and compiles its plugins on every start.
fn open_host(data: &Path, cache: &Path) -> Result<Host, DesktopError> {
    let storage = FileStorage::new(data.join(PLUGINS_FOLDER), STORE_QUOTA);
    let catalog_storage = FileStorage::new(data.join(CATALOGS_FOLDER), STORE_QUOTA);
    let runtime = cache_key(cache)
        .map_err(|error| format!("couldn't read or make the cache's key: {error}"))
        .and_then(|key| {
            WasmtimeRuntime::with_cache(cache, &key).map_err(|error| error.to_string())
        });
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(message) => {
            report(&format!("{message}; compiling every plugin"));
            WasmtimeRuntime::new()?
        }
    };
    let mut host = Host::with_runtime(SEED, storage, catalog_storage, runtime);
    // The host owns the preferences, so every add, a panel a shell opens included, reads your
    // defaults from the one file.
    let _none = host.set_preferences(open_preferences(&data.join("preferences.toml")));
    Ok(host)
}

/// The key that signs the demo's compiled modules, from a `.key` file beside the cache folder,
/// made on the first start. It isn't in the folder, which holds the cache's entries alone.
///
/// Any program running as the user can read this file, so it can forge an entry and run native
/// code in the demo. An app keeps the key in the keychain instead (ADR 0071), which the desktop
/// host can do once it has a keychain backend (#234, #422).
fn cache_key(cache: &Path) -> std::io::Result<[u8; 32]> {
    let path = cache.with_extension("key");
    match fs::read(&path) {
        Ok(bytes) => {
            if let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice()) {
                return Ok(key);
            }
            // A key of another length is replaced, and the cache's entries are compiled again.
            fs::remove_file(&path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let key = random_key();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // A new file, so the mode below holds: an existing file would keep its own.
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(&path)?, &key)?;
    Ok(key)
}

/// 32 random bytes without a random number crate. The first `RandomState` of a thread takes
/// 128 bits from the OS's random source, and each later one adds 1 to its first half, so the
/// four hashes are as hard to guess as those 128 bits. That relies on how std builds
/// `RandomState` today, which is good enough for a key kept in a file anyone running as the user
/// can read. An app takes its key from the OS's random source, as the keychain work of #422
/// will.
fn random_key() -> [u8; 32] {
    use std::hash::{BuildHasher as _, RandomState};

    let mut key = [0; 32];
    for (index, chunk) in key.chunks_exact_mut(8).enumerate() {
        chunk.copy_from_slice(&RandomState::new().hash_one(index).to_le_bytes());
    }
    key
}

/// What [`open_graph`] loaded and built at start.
struct OpenedGraph {
    walk_plugin: String,
    sma_plugin: String,
    walk: NodeId,
    sma: NodeId,
    saved: Vec<SavedWindow>,
}

/// Loads the plugins in `plugins` and opens the workspace in `data`, or builds the walk and its
/// average with the settings the preferences give them if none was saved.
fn open_graph(host: &mut Host, plugins: &Path, data: &Path) -> Result<OpenedGraph, Box<dyn Error>> {
    let walk_plugin = load(host, &plugins.join("achart_test_plugin_random_walk.wasm"))?;
    let sma_plugin = load(host, &plugins.join("achart_plugin_sma.wasm"))?;
    if data.join(WORKSPACE_FILE).is_file() {
        let opened = host.open_workspace(data)?;
        // An app offers to update a copy of your defaults the file has moved on from; the demo
        // names them.
        for plugin in host.outdated_defaults_copies() {
            report(&format!(
                "your defaults for {plugin} changed since the workspace took them"
            ));
        }
        let walk = node_of(host, &walk_plugin.id)?;
        let sma = node_of(host, &sma_plugin.id)?;
        return Ok(OpenedGraph {
            walk_plugin: walk_plugin.id,
            sma_plugin: sma_plugin.id,
            walk,
            sma,
            saved: opened.windows,
        });
    }
    let walk = add_node(host, &walk_plugin)?;
    let sma = add_node(host, &sma_plugin)?;
    host.graph_mut().connect(walk.output(0), sma.input(0))?;
    Ok(OpenedGraph {
        walk_plugin: walk_plugin.id,
        sma_plugin: sma_plugin.id,
        walk,
        sma,
        saved: Vec::new(),
    })
}

/// The path after `--install`, if `args` start with it.
fn install_arg(
    args: &mut Peekable<impl Iterator<Item = String>>,
) -> Result<Option<PathBuf>, &'static str> {
    if args.next_if(|arg| arg == "--install").is_none() {
        return Ok(None);
    }
    let path = args
        .next()
        .ok_or("--install needs the path of a .wasm file")?;
    Ok(Some(PathBuf::from(path)))
}

/// The path after `--shell`, if `args` start with it.
fn shell_arg(
    args: &mut Peekable<impl Iterator<Item = String>>,
) -> Result<Option<PathBuf>, &'static str> {
    if args.next_if(|arg| arg == "--shell").is_none() {
        return Ok(None);
    }
    let path = args
        .next()
        .ok_or("--shell needs the path of a .wasm file")?;
    Ok(Some(PathBuf::from(path)))
}

/// Loads the shell plugin at `path`, and returns its id.
fn load_shell(host: &mut Host, path: &Path) -> Result<String, Box<dyn Error>> {
    let wasm = fs::read(path)?;
    // A shell may hold no permission, so it gets none.
    Ok(host.load_plugin(&wasm, &[])?)
}

/// Starts the loaded shell plugin `id` with `theme`, and tells it the app's `commands` with the
/// chords of `keymap`, but for the reserved ones, whose chords the host keeps.
fn start_shell(
    host: &mut Host,
    id: &str,
    theme: &Theme,
    (commands, keymap): (&Commands, &Keymap),
) -> Result<(), Box<dyn Error>> {
    host.start_shell(id, None, theme, None)?;
    host.shell_installed(commands, keymap, RESERVED);
    if let Some(failure) = host.shell_failure() {
        report(&format!("the shell failed: {failure}"));
    }
    Ok(())
}

/// A plugin the demo loaded: its id, and the schema of the settings its nodes take.
struct Loaded {
    id: String,
    schema: SettingsSchema,
}

/// The mode the demo takes the system to show until the first window says.
const SYSTEM_MODE_AT_START: Mode = Mode::Dark;

/// The demo's settings schema, the appearance `preferences` hold for it, where the theme files
/// are, beside the preferences and in the workspace in `data`, and the theme they give, which
/// `windows` puts their layers on.
fn open_theme(
    preferences: &Preferences,
    data: &Path,
    windows: &mut Windows,
) -> (SettingsSchema, Appearance, ThemeFiles, Theme) {
    let settings = SETTINGS.to_schema();
    let appearance = Appearance::from_settings(&preferences.app(&settings));
    let files = ThemeFiles::beside(preferences.path(), Some(data));
    let stack = build_theme(&appearance, &files, SYSTEM_MODE_AT_START);
    let theme = stack.theme();
    windows.set_theme(stack);
    (settings, appearance, files, theme)
}

/// The theme stack for `appearance` from the theme files in `files`, where the system shows
/// `system_mode`. An app would show the files it left out; the demo prints them.
fn build_theme(appearance: &Appearance, files: &ThemeFiles, system_mode: Mode) -> ThemeStack {
    let options = ThemeOptions {
        system_mode,
        ..ThemeOptions::default()
    };
    let stack = ThemeStack::build(appearance, files, options);
    for problem in stack.problems() {
        report(&format!("left out of the theme: {problem}"));
    }
    stack
}

/// The preferences in the file at `path`. An app would show the problems on a screen; the
/// demo prints them and carries on, with no preferences if the file can't be read.
fn open_preferences(path: &Path) -> Preferences {
    match Preferences::open(path) {
        Ok(preferences) => {
            for damaged in preferences.damaged_lines() {
                report(&format!(
                    "{} line {}: expected {}; the line is left out",
                    path.display(),
                    damaged.line,
                    damaged.expected
                ));
            }
            preferences
        }
        Err(error) => {
            report(&format!("{error}; carrying on without preferences"));
            Preferences::empty(path)
        }
    }
}

/// Tells the user what happened: a save, or a problem the demo carries on after.
#[expect(
    clippy::print_stderr,
    reason = "the demo has no status bar, and its terminal is where it reports to the user"
)]
fn report(message: &str) {
    eprintln!("{message}");
}

/// Compiles `wasm` into the host's module cache on a thread of its own, so the windows keep
/// drawing. The demo never loads plugins from `installed/`, so this only shows what an app does
/// after an install, and the result is dropped: an app would load the plugin on its next start
/// and report a module that doesn't compile then.
fn compile_in_background(host: &Host, wasm: Vec<u8>) {
    let compiler = host.module_compiler();
    let _detached = std::thread::spawn(move || compiler.compile_ahead(&wasm));
}

/// Loads the plugin at `path`, approving every permission it asks for.
fn load(host: &mut Host, path: &Path) -> Result<Loaded, Box<dyn Error>> {
    let wasm =
        fs::read(path).map_err(|error| format!("couldn't read {}: {error}", path.display()))?;
    // An app asks the user which permissions to approve. The demo's plugins ask for none.
    let manifest = read_manifest(&wasm)?;
    let id = host.load_plugin(&wasm, &manifest.permissions)?;
    let schema =
        read_settings_schema(&wasm)?.ok_or_else(|| format!("{id} declares no settings"))?;
    Ok(Loaded { id, schema })
}

/// Adds a node of `plugin` with the settings the preferences give it, and the workspace's copy
/// of your defaults for it.
fn add_node(host: &mut Host, plugin: &Loaded) -> Result<NodeId, Box<dyn Error>> {
    let preferences = held_preferences(host)?;
    let settings = preferences.plugin(&plugin.id, &plugin.schema);
    let your_defaults = preferences.your_defaults(&plugin.id, &plugin.schema);
    Ok(host.add_node(
        &plugin.id,
        settings.encode()?,
        your_defaults.as_your_defaults(),
    )?)
}

/// The preferences the host owns, which `main` hands it before anything reads them.
fn held_preferences(host: &Host) -> Result<&Preferences, Box<dyn Error>> {
    host.preferences()
        .ok_or_else(|| "the host holds no preferences".into())
}

/// The first node of `plugin` in the graph the host opened.
fn node_of(host: &Host, plugin: &str) -> Result<NodeId, Box<dyn Error>> {
    host.graph()
        .descriptions()
        .find(|(_, description)| description.kind == plugin)
        .map(|(node, _)| node)
        .ok_or_else(|| format!("the workspace has no {plugin} node").into())
}

/// The demo's commands and default keybindings, which it declares as a plugin does.
fn app_commands() -> Result<Commands, String> {
    let commands = [
        (TOGGLE_THEME, "Switch between light and dark", "t"),
        (SAVE, "Save the workspace", "control+s"),
        (OPEN_WORKSPACE, "Open workspace", "primary+shift+o"),
        (SAVE_AS, "Save workspace as", "primary+shift+s"),
        (NEW_WINDOW, "Open another window", "n"),
        (MOVE_CHART, "Move the chart into the next window", "m"),
        (EDIT_SETTINGS, "Edit the moving average's settings", "e"),
    ];
    let mut keybindings = Vec::new();
    for (id, _, text) in commands {
        let chord = chord_from_text(text).ok_or_else(|| format!("`{text}` isn't a chord"))?;
        keybindings.push(Keybinding {
            chord,
            command: id.into(),
        });
    }
    Ok(Commands {
        commands: commands
            .iter()
            .map(|&(id, title, _)| achart_host::Command::new(id, title))
            .collect(),
        keybindings,
        menu: Vec::new(),
    })
}

/// The series kind the demo draws its lines with, `achart-series`' [`Line`].
const LINE: &str = "demo.line";
/// The series kind the demo draws the volume with, `achart-series`' [`Histogram`].
const HISTOGRAM: &str = "demo.histogram";

/// What each of the demo's charts shows: the walk's close and its average in the top pane, and
/// the walk's volume under them. Every chart is in link group 1.
struct Charts {
    panes: PaneLayout,
    price: (PaneId, AxisId),
    volume: (PaneId, AxisId),
    walk: NodeId,
    sma: NodeId,
}

impl Charts {
    /// The charts of `walk` and its average `sma`, with the host running the series they show.
    fn new(host: &mut Host, walk: NodeId, sma: NodeId) -> Result<Self, Box<dyn Error>> {
        host.add_native_series(LINE, || Box::new(Line))?;
        host.add_native_series(HISTOGRAM, || Box::new(Histogram))?;
        let mut panes = PaneLayout::default();
        let price = panes
            .panes()
            .first()
            .and_then(|pane| Some((pane.id, pane.axes.first()?.id)))
            .ok_or("the default layout has a pane with an axis")?;
        let volume = panes.add_pane(1, 0.3)?;
        Ok(Self {
            panes,
            price,
            volume,
            walk,
            sma,
        })
    }

    /// Opens the `saved` windows, or a window of one chart if none was saved. A workspace saved
    /// before the demo's charts were the graph's has charts without series, which get them.
    fn restore(
        &self,
        host: &mut Host,
        windows: &mut Windows,
        saved: &[SavedWindow],
    ) -> Result<(), Box<dyn Error>> {
        windows.restore(host.graph(), saved, |_, _, _| ChartView::new())?;
        for key in windows.keys() {
            for chart in windows.shown_charts(key) {
                let placed = host.graph().series_in_order().any(|(_, series)| {
                    series
                        .placements
                        .iter()
                        .any(|placement| placement.chart == chart)
                });
                if !placed {
                    self.add_series(host, chart)?;
                }
            }
        }
        if saved.is_empty() {
            self.open_window(host, windows)?;
        }
        Ok(())
    }

    /// Opens a window of a chart with the walk, its average and its volume on it, as one undo
    /// step.
    fn open_window(&self, host: &mut Host, windows: &mut Windows) -> Result<(), Box<dyn Error>> {
        let new = NewChart {
            view: ChartView::new(),
            chart: Chart {
                range: ChartRange::All,
                panes: self.panes.clone(),
                link: Some(LinkGroup(1)),
            },
            symbol: String::new(),
            timeframe: String::new(),
        };
        host.graph_mut().begin_group();
        let added = match windows.open(host, new) {
            Ok((_, chart)) => self.add_series(host, chart),
            Err(error) => Err(error.into()),
        };
        host.graph_mut().end_group();
        added
    }

    /// Puts the walk's close, its average and its volume on the graph's chart `chart`, owned by
    /// it, so they go when it closes.
    fn add_series(&self, host: &mut Host, chart: ChartId) -> Result<(), Box<dyn Error>> {
        let graph = host.graph_mut();
        for (kind, node, column, (pane, axis)) in [
            (LINE, self.walk, "close", self.price),
            (LINE, self.sma, "sma", self.price),
            (HISTOGRAM, self.walk, "volume", self.volume),
        ] {
            let schema = match kind {
                HISTOGRAM => Histogram::SETTINGS,
                _ => Line::SETTINGS,
            };
            graph.add_series(Series {
                kind: kind.into(),
                settings_version: Some(schema.version),
                settings: schema.defaults().with("column", column).encode()?,
                inputs: vec![node.output(0)],
                owner: Some(achart_core::Owner::Chart(chart)),
                placements: vec![Placement { chart, pane, axis }],
            })?;
        }
        Ok(())
    }
}

/// The walk, which makes a bar each time it's woken, the windows of charts of it, the
/// workspace's folder, what the keys and the preferences decide, and the permission prompt of
/// a plugin being installed.
struct Demo {
    walk_plugin: String,
    sma_plugin: String,
    walk: NodeId,
    /// The moving average, whose settings form E opens.
    sma: NodeId,
    /// The moving average's settings form, while it is open.
    form: Option<Form>,
    /// The folder dialog waiting for the user's answer, if any.
    folder_dialog: Option<(DialogId, FolderPurpose)>,
    windows: Windows,
    /// What each chart shows.
    charts: Charts,
    /// The workspace's folder.
    data: PathBuf,
    keymap: Keymap,
    /// The demo's settings schema.
    settings: SettingsSchema,
    /// The theme, overlays and mode the user picked, which `theme` is built from.
    appearance: Appearance,
    /// Where the theme files are: `themes` and `theme.toml` beside the preferences, and the
    /// workspace's `theme.toml`.
    theme_files: ThemeFiles,
    /// The windows' theme, which the prompt lays out with too.
    theme: Theme,
    /// The mode the system shows, which `theme` follows if the user picked `system`.
    system_mode: Mode,
    installs: PluginFolder,
    install: Option<Install>,
    /// What became of the install, shown at the bottom of each window.
    status: Option<String>,
}

/// A settings form that is open: the node, view, layers of its stack, the one it edits, and what
/// the form keeps.
struct Form {
    node: NodeId,
    view: View,
    stack: Vec<LayerTarget>,
    labels: Vec<String>,
    target: usize,
    screen: SettingsScreen,
    /// The pointer's cursor over it.
    cursor: Cursor,
    /// The focused field's caret, where the input method's window goes.
    text_area: Option<TextArea>,
}

impl Form {
    /// Opens the settings form for `node`, starting on `initial` if given (or the node's own
    /// layer otherwise) and showing `view` fields.
    fn open(
        host: &Host,
        node: NodeId,
        initial: Option<&LayerTarget>,
        view: View,
    ) -> Result<Self, Box<dyn Error>> {
        let stack = host.settings_stack(Subject::Node(node))?;
        let target = initial
            .and_then(|wanted| stack.iter().position(|layer| layer == wanted))
            .or_else(|| {
                stack
                    .iter()
                    .rposition(|layer| matches!(layer.scope, TargetScope::Node(_)))
            })
            .unwrap_or(0);
        Ok(Self {
            node,
            view,
            labels: stack.iter().map(target_label).collect(),
            stack,
            target,
            screen: SettingsScreen::new(),
            cursor: Cursor::Arrow,
            text_area: None,
        })
    }

    /// Makes `edits` in the host, and says whether the form should close.
    fn make(&mut self, host: &mut Host, edits: Vec<FormEdit>) -> Result<bool, Box<dyn Error>> {
        for edit in edits {
            let Some(layer) = self.stack.get(self.target) else {
                return Ok(true);
            };
            match edit {
                FormEdit::Set { field, value } => {
                    host.set_layer_value(layer, &field, Some(value))?;
                }
                FormEdit::Reset { field } => host.set_layer_value(layer, &field, None)?,
                FormEdit::Target(index) => self.target = index,
                // The demo has no colour picker; the colour is typed.
                FormEdit::PickColour { .. } => {}
                FormEdit::Close => return Ok(true),
            }
        }
        Ok(false)
    }
}

/// A plugin being installed, and its prompt.
struct Install {
    file: PluginFile,
    prompt: PermissionPrompt,
}

impl Install {
    /// Reads the plugin at `path` and starts its prompt from the approval of any installed
    /// plugin with the same id.
    fn start(installs: &PluginFolder, path: &Path) -> Result<Self, Box<dyn Error>> {
        let file = PluginFile::read(path)?;
        let replaces = installs.replaces(&file)?;
        // A damaged grants file starts the prompt afresh, and the install writes over it.
        let previous = installs.approval(&file.manifest().id).ok().flatten();
        let prompt = PermissionPrompt::install(&file, replaces, previous.as_ref());
        Ok(Self { file, prompt })
    }
}

impl Demo {
    /// Switches between light and dark mode, and saves the choice. A save that fails still
    /// switches the mode for this run.
    fn toggle_theme(&mut self, host: &mut Host) {
        // The user's mode, not the theme's: a theme fixed to one mode would swallow the toggle.
        self.appearance.mode = match self.appearance.mode.mode(self.system_mode) {
            Mode::Light => ModeSetting::Dark,
            Mode::Dark => ModeSetting::Light,
        };
        self.rebuild_theme();
        let Some(preferences) = host.preferences_mut() else {
            report("couldn't save the theme: the host holds no preferences");
            return;
        };
        let settings = self.appearance.write(preferences.app(&self.settings));
        if let Err(error) = preferences.set_app(&self.settings, settings) {
            report(&format!("couldn't save the theme: {error}"));
        }
    }

    /// Builds the theme again, as the appearance and the system's mode give it.
    fn rebuild_theme(&mut self) {
        let stack = build_theme(&self.appearance, &self.theme_files, self.system_mode);
        self.theme = stack.theme();
        self.windows.set_theme(stack);
    }

    /// Runs the demo's command `command`, pressed in `window`, and says whether the windows
    /// should draw again.
    fn run_command(&mut self, host: &mut Host, window: WindowKey, command: &str) -> bool {
        match command {
            TOGGLE_THEME => self.toggle_theme(host),
            SAVE => {
                self.save(host);
                return false;
            }
            OPEN_WORKSPACE => {
                self.ask_folder(host, window, FolderPurpose::Open);
                return false;
            }
            SAVE_AS => {
                self.ask_folder(host, window, FolderPurpose::SaveInto);
                return false;
            }
            NEW_WINDOW => {
                if let Err(error) = self.charts.open_window(host, &mut self.windows) {
                    report(&format!("couldn't open a window: {error}"));
                }
            }
            MOVE_CHART => self.move_focused_chart(host, window),
            EDIT_SETTINGS => match Form::open(host, self.sma, None, View::Full) {
                Ok(form) => self.form = Some(form),
                Err(error) => report(&format!("couldn't open the settings: {error}")),
            },
            _ => return false,
        }
        true
    }

    /// Runs the command the keymap binds to `input`, if it is a key bound to one, pressed in
    /// `window`, and says whether the windows should draw again. `None` if `input` isn't a key
    /// with a command, so it goes on to the windows.
    fn press(&mut self, host: &mut Host, window: WindowKey, input: &Input) -> Option<bool> {
        let Input::Key(key) = input else {
            return None;
        };
        // A bound key runs its command only, and doesn't reach the chart.
        let command = self.keymap.command_for(key)?.clone();
        Some(self.run(host, window, &command))
    }

    /// Runs `command`, pressed in `window`, and says whether the windows should draw again:
    /// the demo's own here, the shell's in the shell, and another plugin's on the bus, which
    /// hands it to the plugin's nodes at the next step.
    fn run(&mut self, host: &mut Host, window: WindowKey, command: &CommandRef) -> bool {
        let redraw = match self.windows.run_command(host, window, command) {
            Ok(CommandRun::App) => self.run_command(host, window, &command.command),
            Ok(CommandRun::Shell { redraw }) => redraw,
            Ok(CommandRun::Queued) => false,
            // The bus is full until the next step, or the plugin has gone: the key press is
            // lost, and the demo carries on.
            Err(error) => {
                report(&format!("couldn't run the command: {error}"));
                false
            }
        };
        self.apply_shell_effects(host) || redraw
    }

    /// Applies actions the shell requested through its host calls since the last check.
    fn apply_shell_effects(&mut self, host: &mut Host) -> bool {
        let mut redraw = false;
        for effect in self.windows.take_shell_effects() {
            match effect {
                ShellEffect::WindowOpened { chart, .. } | ShellEffect::ChartSplit { chart, .. } => {
                    if let Err(error) = self.charts.add_series(host, chart) {
                        report(&format!("couldn't wire the new chart: {error}"));
                    }
                    redraw = true;
                }
                ShellEffect::RunCommand {
                    window, command, ..
                } => {
                    redraw |= self.run_command(host, window, &command);
                }
                ShellEffect::OpenSettings {
                    node, target, view, ..
                } => match Form::open(host, node, Some(&target), view) {
                    Ok(form) => {
                        self.form = Some(form);
                        redraw = true;
                    }
                    Err(error) => report(&format!("couldn't open the settings: {error}")),
                },
                ShellEffect::SymbolChanged(_)
                | ShellEffect::TimeframeChanged { .. }
                | ShellEffect::PanelOpened { .. }
                | ShellEffect::PanelClosed { .. }
                | ShellEffect::PluginManager
                | ShellEffect::RestorePlugin { .. }
                | ShellEffect::Install
                | ShellEffect::OpenPalette { .. }
                | ShellEffect::ShellChanged(_)
                | ShellEffect::Reserved { .. } => {}
            }
        }
        redraw
    }

    /// Saves the graph and the windows as the workspace.
    fn save(&self, host: &mut Host) {
        // A failed save leaves the old workspace, so the demo reports it and runs on.
        let message = match host.save_workspace(&self.data, &self.windows.saved()) {
            Ok(()) => format!("saved the workspace in {}", self.data.display()),
            Err(error) => format!("couldn't save the workspace: {error}"),
        };
        report(&message);
    }

    /// Opens the system folder dialog for `purpose` over `window`.
    fn ask_folder(&mut self, host: &mut Host, window: WindowKey, purpose: FolderPurpose) {
        let title = match purpose {
            FolderPurpose::Open => "Open workspace",
            FolderPurpose::SaveInto => "Save workspace as",
        };
        let request = FolderRequest {
            purpose,
            title: title.into(),
            start: Some(self.data.clone()),
        };
        match host.choose_folder(Some(window), request) {
            Ok(id) => self.folder_dialog = Some((id, purpose)),
            Err(busy) => report(&busy.to_string()),
        }
    }

    /// Switches the demo's workspace to `folder` and restores its windows.
    fn open_chosen(&mut self, host: &mut Host, folder: PathBuf) -> bool {
        let opened = match host.open_workspace(&folder) {
            Ok(opened) => opened,
            Err(error) => {
                report(&format!("couldn't open {}: {error}", folder.display()));
                return false;
            }
        };
        // The graph has been replaced, so any open settings form refers to the old nodes.
        let closed_form = self.form.take().is_some();
        if let (Ok(walk), Ok(sma)) = (
            node_of(host, &self.walk_plugin),
            node_of(host, &self.sma_plugin),
        ) {
            self.walk = walk;
            self.sma = sma;
            self.charts.walk = walk;
            self.charts.sma = sma;
        }
        let mut windows = Windows::new(host.bus());
        if let Err(error) = self.charts.restore(host, &mut windows, &opened.windows) {
            report(&format!("couldn't restore windows: {error}"));
            return closed_form;
        }
        self.windows = windows;
        self.switch_data(host, folder);
        report(&format!("opened the workspace in {}", self.data.display()));
        true
    }

    /// Saves the workspace into `folder`, switching `self.data` to it if the save succeeds.
    /// Returns whether the windows should draw again.
    fn save_chosen(&mut self, host: &mut Host, folder: PathBuf) -> bool {
        match host.save_workspace(&folder, &self.windows.saved()) {
            Ok(()) => {
                self.switch_data(host, folder);
                report(&format!("saved the workspace in {}", self.data.display()));
                true
            }
            Err(error) => {
                report(&format!("couldn't save the workspace: {error}"));
                false
            }
        }
    }

    /// Moves the workspace's theme files to `folder` and rebuilds the theme stack.
    fn switch_data(&mut self, host: &Host, folder: PathBuf) {
        let Some(preferences) = host.preferences() else {
            report("couldn't find the theme files: the host holds no preferences");
            return;
        };
        self.data = folder;
        self.theme_files = ThemeFiles::beside(preferences.path(), Some(&self.data));
        self.rebuild_theme();
    }

    /// Once the user has decided, closes the prompt, installs the plugin if they approved it
    /// and starts compiling it for the next launch, and shows the result in the status line.
    fn finish_install(&mut self, host: &Host) {
        let Some(install) = &self.install else {
            return;
        };
        let id = &install.file.manifest().id;
        match install.prompt.decision() {
            None => return,
            Some(Decision::Approved(approval)) => {
                self.status = Some(match self.installs.install(&install.file, approval) {
                    Ok(()) => {
                        compile_in_background(host, install.file.wasm().to_vec());
                        format!("Installed {id} into {}", self.installs.folder().display())
                    }
                    Err(error) => format!("Couldn't install {id}: {error}"),
                });
            }
            Some(Decision::Refused) => self.status = Some(format!("{id} wasn't installed")),
        }
        self.install = None;
    }

    /// Moves the chart last clicked in `from` into the window after it, or the first, beside
    /// that window's first chart, or as its only chart if it holds panels alone.
    fn move_focused_chart(&mut self, host: &mut Host, from: WindowKey) {
        let keys = self.windows.keys();
        let to = keys
            .iter()
            .find(|&&key| key > from)
            .or_else(|| keys.first())
            .copied();
        let chart = self.windows.window(from).and_then(ChartWindow::focus);
        let (Some(to), Some(chart)) = (to, chart) else {
            return;
        };
        let next_to = self
            .windows
            .window(to)
            .and_then(ChartWindow::layout)
            .and_then(|layout| layout.charts().first().map(|&(id, _)| id))
            // A window without charts takes the chart as its only one, beside nothing.
            .unwrap_or(ChartId(0));
        let beside = Beside {
            next_to,
            direction: Direction::LeftToRight,
            place: Place::After,
        };
        // With one window open, `to` is `from` and the move is refused, which changes nothing.
        let _refused = self.windows.move_chart(host, chart, to, beside);
    }
}

impl MultiWindowApp for Demo {
    fn before_step(&mut self, host: &mut Host, _now: Timestamp) -> Result<(), DesktopError> {
        host.graph_mut().wake(self.walk);
        // The demo saves no journal, so it drops each step's to keep memory flat.
        drop(host.take_journal());
        Ok(())
    }

    fn windows(&self) -> Vec<(WindowKey, String)> {
        self.windows
            .keys()
            .into_iter()
            .map(|key| {
                let title = format!(
                    "AChartEngine demo {}: a random walk and its moving average",
                    key.0
                );
                (key, title)
            })
            .collect()
    }

    fn chart_windows(&self) -> Option<&Windows> {
        Some(&self.windows)
    }

    fn frame(&self, window: WindowKey) -> WindowFrame {
        self.windows.frame(window)
    }

    fn frame_changed(&mut self, window: WindowKey, frame: WindowFrame) {
        self.windows.set_frame(window, frame);
    }

    fn input(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        // The prompt covers every window and takes their events while it's open, so the charts
        // can't be used around it.
        if let Some(install) = &mut self.install {
            let changed = install
                .prompt
                .input(input, &self.theme, size, host.measurer());
            self.finish_install(host);
            return Ok(changed);
        }
        if let Some(form) = &mut self.form {
            // The form covers the windows and takes their events while it's open.
            let layer = form.stack.get(form.target).cloned();
            let Some(layer) = layer else {
                self.form = None;
                return Ok(true);
            };
            let response = {
                let built = host.settings_form(Subject::Node(form.node), &layer, form.view, None);
                let built = built?;
                let context = FormContext {
                    form: &built,
                    title: "Moving average",
                    targets: &form.labels,
                    target: form.target,
                };
                form.screen
                    .input(&context, input, &self.theme, host.measurer())
            };
            form.cursor = response.cursor;
            match form.make(host, response.edits) {
                Ok(false) => {}
                Ok(true) => self.form = None,
                Err(error) => report(&format!("couldn't change the setting: {error}")),
            }
            return Ok(response.redraw);
        }
        // A shell gets the keys before the keymap, but for the chords the host keeps, which it
        // never gets, even on a repeat or release (ADR 0064).
        if host.shell().is_some() {
            if let Input::Key(key) = input
                && self.keymap.is_reserved(key, RESERVED)
            {
                if let Some(command) = self.keymap.reserved(key, RESERVED) {
                    let command = command.command.clone();
                    return Ok(self.run_command(host, window, &command));
                }
                return Ok(false);
            }
            let routed = self.windows.input(host, window, input, size)?;
            let effected = self.apply_shell_effects(host);
            if routed.used {
                return Ok(routed.redraw || effected);
            }
            let pressed = self.press(host, window, input);
            return Ok(pressed.unwrap_or(false) || routed.redraw || effected);
        }
        if let Some(redraw) = self.press(host, window, input) {
            return Ok(redraw);
        }
        // The demo opens no panels, so the keymap runs before the windows see a key.
        self.windows
            .input(host, window, input, size)
            .map(|routed| routed.redraw)
    }

    fn take_title_bar_press(&mut self, window: WindowKey) -> bool {
        if self.install.is_some() || self.form.is_some() {
            return false;
        }
        self.windows.take_title_bar_press(window)
    }

    fn delivered(&mut self, host: &mut Host) -> Result<bool, DesktopError> {
        // The demo has no chart symbols and no palette, so no sources follow one and there is no
        // preview to abandon.
        let (changed, _symbols) = self.windows.receive(host, &mut |_, _| {});
        // A shell that failed while one window drew leaves every window to its placement.
        let followed = self.windows.follow_shell(host);
        Ok(changed || followed)
    }

    fn draw(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        let mut commands = self.windows.draw_window(host, window, size, &self.theme)?;
        for problem in host.series_mut().take_problems() {
            report(&format!("{}: {}", problem.series, problem.kind));
        }
        // The status line goes under the prompt and the form, which cover the window.
        if let Some(status) = &self.status {
            // Window heights are far below where `f32` loses whole pixels.
            #[expect(clippy::cast_precision_loss, reason = "window heights fit in f32")]
            let bottom = size.height as f32;
            commands.push(Command::Text {
                origin: Point::new(STATUS_MARGIN, bottom - STATUS_MARGIN),
                content: status.clone(),
                size: Length::Token(LengthToken::TextMd),
                color: Paint::Token(ColorToken::Text),
                font: FontToken::Ui.into(),
                weight: WeightToken::Text.into(),
            });
        }
        if let Some(install) = &self.install {
            commands.extend(
                install
                    .prompt
                    .draw(&self.theme, size, host.measurer())
                    .commands,
            );
        }
        if let Some(form) = &mut self.form
            && let Some(layer) = form.stack.get(form.target).cloned()
        {
            let built = host.settings_form(Subject::Node(form.node), &layer, form.view, None);
            let built = built?;
            let context = FormContext {
                form: &built,
                title: "Moving average",
                targets: &form.labels,
                target: form.target,
            };
            let frame = form
                .screen
                .draw(&context, &self.theme, size, host.measurer());
            form.text_area = frame.text_area;
            commands.extend(frame.commands);
        }
        Ok(commands)
    }

    fn close_requested(&mut self, host: &mut Host, window: WindowKey) -> Result<(), DesktopError> {
        // The demo saves nothing, so a window closes at once.
        self.windows.close(host, window);
        Ok(())
    }

    fn focused(&mut self, host: &mut Host, window: WindowKey, focused: bool) -> bool {
        self.windows.set_focused(host, window, focused)
    }

    fn theme(&self) -> Option<&Theme> {
        Some(&self.theme)
    }

    fn system_mode_changed(&mut self, mode: Mode) -> bool {
        self.system_mode = mode;
        if self.appearance.mode != ModeSetting::System {
            return false;
        }
        self.rebuild_theme();
        true
    }

    fn window_theme(&self, window: WindowKey) -> Option<&Theme> {
        self.windows.theme(window).or(Some(&self.theme))
    }

    fn text(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        event: TextEvent,
    ) -> Result<bool, DesktopError> {
        // The prompt takes no text, and nothing behind it may get any while it's open.
        if self.install.is_some() {
            return Ok(false);
        }
        let Some(form) = &mut self.form else {
            let redraw = self.windows.text(host, window, event).redraw;
            return Ok(self.apply_shell_effects(host) || redraw);
        };
        let Some(layer) = form.stack.get(form.target).cloned() else {
            return Ok(false);
        };
        let response = {
            let built = host.settings_form(Subject::Node(form.node), &layer, form.view, None);
            let built = built?;
            let context = FormContext {
                form: &built,
                title: "Moving average",
                targets: &form.labels,
                target: form.target,
            };
            form.screen
                .text(&context, &event, &self.theme, host.measurer())
        };
        match form.make(host, response.edits) {
            Ok(false) => {}
            Ok(true) => self.form = None,
            Err(error) => report(&format!("couldn't change the setting: {error}")),
        }
        Ok(response.redraw)
    }

    fn cursor(&self, window: WindowKey) -> Cursor {
        if self.install.is_some() {
            return Cursor::Arrow;
        }
        self.form
            .as_ref()
            .map_or_else(|| self.windows.cursor(window), |form| form.cursor)
    }

    fn text_area(&self, host: &Host, window: WindowKey) -> Option<TextArea> {
        if self.install.is_some() {
            return None;
        }
        match &self.form {
            Some(form) => form.text_area,
            None => self.windows.text_area(host, window),
        }
    }

    fn folder_chosen(
        &mut self,
        host: &mut Host,
        id: DialogId,
        answer: FolderAnswer,
    ) -> Result<bool, DesktopError> {
        let Some((pending, purpose)) = self.folder_dialog.take() else {
            return Ok(false);
        };
        if pending != id {
            self.folder_dialog = Some((pending, purpose));
            return Ok(false);
        }
        match answer {
            FolderAnswer::Chosen(folder) => {
                return Ok(match purpose {
                    FolderPurpose::Open => self.open_chosen(host, folder),
                    FolderPurpose::SaveInto => self.save_chosen(host, folder),
                });
            }
            FolderAnswer::Cancelled => {}
            FolderAnswer::NoWorkspace(folder) => {
                report(&format!("{} holds no workspace", folder.display()));
            }
            FolderAnswer::Newer { folder, version } => {
                report(&format!(
                    "{} is workspace format version {version}, newer than this engine",
                    folder.display()
                ));
            }
            FolderAnswer::Damaged { folder, error } => {
                report(&format!("{} is damaged: {error}", folder.display()));
            }
            FolderAnswer::HoldsWorkspace(folder) => {
                report(&format!("{} already holds a workspace", folder.display()));
            }
            FolderAnswer::NotEmpty(folder) => {
                report(&format!("{} isn't empty", folder.display()));
            }
            FolderAnswer::Unreadable { path, error } => {
                report(&format!("couldn't read {}: {error}", path.display()));
            }
            FolderAnswer::Failed(error) => {
                report(&format!("couldn't start the folder dialog: {error}"));
            }
        }
        Ok(false)
    }
}
