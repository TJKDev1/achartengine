//! A random walk and its 20-bar moving average, both plugins, on a plain chart.
//!
//! Usage: `achart-demo [plugin folder] [data folder]`. The plugin folder holds the wasm32
//! builds of `achart-test-plugin-random-walk` and `achart-plugin-sma`, and defaults to
//! `target/wasm32-unknown-unknown/release`; `demo/run.sh` builds them and starts the demo.
//! Plugins keep their stores under the data folder, `target/demo-data` by default.
//!
//! The walk makes a bar every quarter second. Drag to pan, turn the wheel to zoom, and press
//! Home to see every bar again.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use achart_core::{NodeId, Timestamp};
use achart_desktop::{
    App, ChartView, DesktopError, FileStorage, Host, PhysicalSize, Plot, WindowOptions, run,
};
use achart_draw::input::Input;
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

    let chart = ChartView::new(vec![
        plot(walk, "close", ColorToken::Line),
        plot(sma, "sma", ColorToken::Neutral),
    ]);
    let options = WindowOptions {
        title: format!("AChartEngine demo: random walk, SMA {AVERAGE_BARS}"),
        step_every: Duration::from_millis(250),
        theme: Theme::default(),
    };
    run(host, Demo { walk, chart }, options)?;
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

/// The walk, which makes a bar each time it's woken, and the chart.
struct Demo {
    walk: NodeId,
    chart: ChartView,
}

impl App for Demo {
    fn before_step(&mut self, host: &mut Host, _now: Timestamp) -> Result<(), DesktopError> {
        host.graph_mut().wake(self.walk);
        // The demo saves no journal, so it drops each step's to keep memory flat.
        drop(host.take_journal());
        Ok(())
    }

    fn input(
        &mut self,
        host: &mut Host,
        input: &Input,
        size: PhysicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        self.chart.input(host.graph(), input, size)
    }

    fn draw(&mut self, host: &Host, size: PhysicalSize<u32>) -> Result<Vec<Command>, DesktopError> {
        self.chart.draw(host.graph(), size)
    }
}
