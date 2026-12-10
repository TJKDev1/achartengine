//! A random walk and its 20-bar moving average, both plugins, on a plain chart.
//!
//! Usage: `achart-demo [plugin folder] [data folder]`. The plugin folder holds the wasm32
//! builds of `achart-test-plugin-random-walk` and `achart-plugin-sma`, and defaults to
//! `target/wasm32-unknown-unknown/release`; `demo/run.sh` builds them and starts the demo.
//! Plugins keep their stores under the data folder, `target/demo-data` by default.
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
use achart_desktop::achart_view::{Chart, Direction, LinkGroup, PaneLayout, Place, Viewport};
use achart_desktop::{
    Beside, ChartView, DesktopError, FileStorage, Host, MultiWindowApp, PhysicalSize, Plot,
    WindowKey, WindowOptions, Windows, run_windows,
};
use achart_draw::input::{Input, Key, KeyState};
use achart_draw::theme::{ColorToken, LengthToken, Theme};
use achart_draw::{Command, Length, Paint, Stroke};
use achart_host::{read_manifest, read_settings_schema};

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

    let mut host = Host::new(SEED, FileStorage::new(data.join("plugins"), STORE_QUOTA))?;
    let walk = add_plugin(
        &mut host,
        &plugins.join("achart_test_plugin_random_walk.wasm"),
        &[],
    )?;
    let sma = add_plugin(
        &mut host,
        &plugins.join("achart_plugin_sma.wasm"),
        &[("period", AVERAGE_BARS)],
    )?;
    host.graph_mut().connect(walk.output(0), sma.input(0))?;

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
    };
    run_windows(host, demo, options)?;
    Ok(())
}

/// Loads the plugin at `path`, approving every permission it asks for, and adds a node of it
/// with its default settings and `settings` on top.
fn add_plugin(
    host: &mut Host,
    path: &Path,
    settings: &[(&str, i64)],
) -> Result<NodeId, Box<dyn Error>> {
    let wasm =
        fs::read(path).map_err(|error| format!("couldn't read {}: {error}", path.display()))?;
    // An app asks the user which permissions to approve. The demo's plugins ask for none.
    let manifest = read_manifest(&wasm)?;
    let id = host.load_plugin(&wasm, &manifest.permissions)?;
    let mut values = read_settings_schema(&wasm)?
        .ok_or_else(|| format!("{id} declares no settings"))?
        .defaults();
    for &(name, value) in settings {
        values = values.with(name, value);
    }
    Ok(host.add_node(&id, values.encode()?)?)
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

/// The walk, which makes a bar each time it's woken, and the windows of charts of it.
struct Demo {
    walk: NodeId,
    windows: Windows,
    /// What each chart draws.
    plots: Vec<Plot>,
    /// Each chart's link group.
    linked: Chart,
}

impl Demo {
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
        let _same = self.windows.move_chart(from, chart, to, beside);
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
