//! A random walk and its 20-bar moving average, both plugins, on a plain chart.
//!
//! Usage: `achart-demo [plugin folder] [data folder]`. The plugin folder holds the wasm32
//! builds of `achart-test-plugin-random-walk` and `achart-plugin-sma`, and defaults to
//! `target/wasm32-unknown-unknown/release`; `demo/run.sh` builds them and starts the demo.
//! The data folder, `target/demo-data` by default, is a workspace: Ctrl+S saves the graph there,
//! and the demo opens it on start if it was saved before. Plugins keep their stores in it. The
//! chart's range isn't saved: the walk dates each bar at the time it makes it, so a range from
//! an earlier run would show none of this run's bars.
//!
//! The walk makes a bar every quarter second. Drag to pan, turn the wheel to zoom, and press
//! Home to see every bar again. N opens another window on the same graph, and M moves the
//! chart last clicked into another window, beside its charts. Every chart is in one link
//! group, so the crosshair of one shows in all of them.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use achart_core::{NodeId, Timestamp};
use achart_desktop::{
    Beside, ChartView, DesktopError, FileStorage, Host, MultiWindowApp, PLUGINS_FOLDER,
    PhysicalSize, Plot, WORKSPACE_FILE, WindowKey, WindowOptions, Windows, run_windows,
};
use achart_draw::input::{Input, Key, KeyState};
use achart_draw::theme::{ColorToken, LengthToken, Theme};
use achart_draw::{Command, Length, Paint, Stroke};
use achart_host::settings_schema::SettingsSchema;
use achart_host::{read_manifest, read_settings_schema};
use achart_view::{Chart, Direction, LinkGroup, PaneLayout, Place, Viewport};

/// The random numbers the walk draws from. Any seed works.
const SEED: u64 = 7;
/// How many bytes each plugin may keep in its store: 1 MiB.
const STORE_QUOTA: usize = 1 << 20;
/// How many bars the moving average spans.
const AVERAGE_BARS: i64 = 20;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let plugins = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "target/wasm32-unknown-unknown/release".into()),
    );
    let data = PathBuf::from(args.next().unwrap_or_else(|| "target/demo-data".into()));

    let mut host = Host::new(
        SEED,
        FileStorage::new(data.join(PLUGINS_FOLDER), STORE_QUOTA),
    )?;
    let walk_plugin = load(
        &mut host,
        &plugins.join("achart_test_plugin_random_walk.wasm"),
    )?;
    let sma_plugin = load(&mut host, &plugins.join("achart_plugin_sma.wasm"))?;
    let (walk, sma) = if data.join(WORKSPACE_FILE).is_file() {
        host.open_workspace(&data)?;
        (
            node_of(&host, &walk_plugin.id)?,
            node_of(&host, &sma_plugin.id)?,
        )
    } else {
        let walk = add_node(&mut host, &walk_plugin, &[])?;
        let sma = add_node(&mut host, &sma_plugin, &[("period", AVERAGE_BARS)])?;
        host.graph_mut().connect(walk.output(0), sma.input(0))?;
        (walk, sma)
    };

    let mut windows = Windows::new(host.bus());
    let plots = vec![
        plot(walk, "close", ColorToken::Line),
        plot(sma, "sma", ColorToken::Neutral),
    ];
    let linked = Chart {
        // The view shows every bar until the user moves it, so this range isn't drawn.
        viewport: Viewport::new(Timestamp(0), Timestamp(1))?,
        panes: PaneLayout::default(),
        link: Some(LinkGroup(1)),
        symbol: None,
    };
    windows.open(ChartView::new(plots.clone()), linked.clone());
    let options = WindowOptions {
        title: String::new(),
        step_every: Duration::from_millis(250),
        theme: Theme::default(),
    };
    let demo = Demo {
        walk,
        windows,
        plots,
        linked,
        data,
    };
    run_windows(host, demo, options)?;
    Ok(())
}

/// A plugin the demo loaded: its id, and the schema of the settings its nodes take.
struct Loaded {
    id: String,
    schema: SettingsSchema,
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

/// Adds a node of `plugin` with its default settings and `settings` on top.
fn add_node(
    host: &mut Host,
    plugin: &Loaded,
    settings: &[(&str, i64)],
) -> Result<NodeId, Box<dyn Error>> {
    let mut values = plugin.schema.defaults();
    for &(name, value) in settings {
        values = values.with(name, value);
    }
    Ok(host.add_node(&plugin.id, values.encode()?)?)
}

/// The first node of `plugin` in the graph the host opened.
fn node_of(host: &Host, plugin: &str) -> Result<NodeId, Box<dyn Error>> {
    host.graph()
        .descriptions()
        .find(|(_, description)| description.kind == plugin)
        .map(|(node, _)| node)
        .ok_or_else(|| format!("the workspace has no {plugin} node").into())
}

fn plot(node: NodeId, column: &str, color: ColorToken) -> Plot {
    Plot {
        port: node.output(0),
        column: column.into(),
        stroke: Stroke {
            color: Paint::Token(color),
            width: Length::Token(LengthToken::LineWidth),
        },
    }
}

/// The walk, which makes a bar each time it's woken, the windows of charts of it, and the
/// workspace's folder.
struct Demo {
    walk: NodeId,
    windows: Windows,
    /// What each chart draws.
    plots: Vec<Plot>,
    /// Each chart's link group.
    linked: Chart,
    data: PathBuf,
}

impl Demo {
    /// Saves the graph as the workspace.
    fn save(&self, host: &mut Host) {
        // A failed save leaves the old workspace, so the demo reports it and runs on.
        let report = match host.save_workspace(&self.data, None) {
            Ok(()) => format!("saved the workspace in {}", self.data.display()),
            Err(error) => format!("couldn't save the workspace: {error}"),
        };
        report_save(&report);
    }

    /// Moves the chart last clicked in `from` into the window after it, or the first, beside
    /// that window's first chart.
    fn move_focused_chart(&mut self, from: WindowKey) {
        let keys = self.windows.keys();
        let to = keys
            .iter()
            .find(|&&key| key > from)
            .or_else(|| keys.first())
            .copied();
        let (Some(to), Some(window)) = (to, self.windows.window(from)) else {
            return;
        };
        let chart = window.focus();
        let next_to = self
            .windows
            .window(to)
            .and_then(|window| window.layout().charts().first().map(|&(id, _)| id));
        let Some(next_to) = next_to else {
            return;
        };
        let beside = Beside {
            next_to,
            direction: Direction::LeftToRight,
            place: Place::After,
        };
        // With one window open, `to` is `from` and the move is refused, which changes nothing.
        let _refused = self.windows.move_chart(from, chart, to, beside);
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the demo has no status bar, so it tells the terminal it was started from"
)]
fn report_save(report: &str) {
    eprintln!("{report}");
}

/// Whether `input` is Ctrl+S going down.
fn is_save(input: &Input) -> bool {
    let Input::Key(event) = input else {
        return false;
    };
    let s = matches!(&event.key, Key::Character(text) if text.eq_ignore_ascii_case("s"));
    s && event.modifiers.control && event.state == KeyState::Pressed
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
                    "AChartEngine demo {}: random walk, SMA {AVERAGE_BARS}",
                    key.0
                );
                (key, title)
            })
            .collect()
    }

    fn input(
        &mut self,
        host: &mut Host,
        window: WindowKey,
        input: &Input,
        size: PhysicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        if is_save(input) {
            self.save(host);
            return Ok(false);
        }
        if let Input::Key(event) = input
            && event.state == KeyState::Pressed
        {
            match &event.key {
                Key::Character(text) if text == "n" => {
                    let view = ChartView::new(self.plots.clone());
                    self.windows.open(view, self.linked.clone());
                    return Ok(true);
                }
                Key::Character(text) if text == "m" => {
                    self.move_focused_chart(window);
                    return Ok(true);
                }
                Key::Character(_) | Key::Named(_) | Key::Other => {}
            }
        }
        self.windows.input(host.graph(), window, input, size)
    }

    fn delivered(&mut self, _: &mut Host) -> Result<bool, DesktopError> {
        // The demo's charts have no symbol, so no sources follow one.
        let (changed, _symbols) = self.windows.receive();
        Ok(changed)
    }

    fn draw(
        &mut self,
        host: &Host,
        window: WindowKey,
        size: PhysicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        self.windows.draw(host.graph(), window, size)
    }

    fn close_requested(&mut self, window: WindowKey) {
        self.windows.close(window);
    }

    fn focused(&mut self, window: WindowKey, focused: bool) {
        self.windows.set_focused(window, focused);
    }
}
