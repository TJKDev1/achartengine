# Your first plugin

This guide takes you from an empty folder to a moving average that runs as a plugin in a graph.
You write the indicator in Rust with `achart-sdk` and build it into a WebAssembly module. Then
you write a short Rust program that loads the module with the wasmtime host, connects it to a
source of bars and prints the averages it computes.

There is no app to install plugins into yet, and nothing is on crates.io, so the program plays
the part of the app and the crates come straight from the repository. The code below is built
and tested by CI from [`examples/first-plugin`](https://github.com/TJKDev1/achartengine/blob/main/examples/first-plugin), so it matches the
current engine. The [glossary](../GLOSSARY.md) defines the terms the guide uses, such as
**node**, **settings schema** and **grants**.

## What you need

You need Rust 1.97 or newer with the `wasm32-unknown-unknown` target, which
[rustup](https://rustup.rs) adds:

```sh
rustup target add wasm32-unknown-unknown
```

## Make the workspace

The plugin and the program are two crates: the plugin is built for WebAssembly and the program
for your machine. A Cargo workspace keeps them in one folder with one `target` directory. Make
these folders and files:

```text
first-plugin/
  Cargo.toml
  sma/
    Cargo.toml
    src/lib.rs
  run/
    Cargo.toml
    src/main.rs
```

`first-plugin/Cargo.toml` lists the two crates:

```toml
[workspace]
resolver = "3"
members = ["sma", "run"]
```

`sma/Cargo.toml` makes the plugin a `cdylib`, the kind of library that builds into a `.wasm`
module, and takes `achart-sdk` from the repository:

```toml
[package]
name = "sma"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
achart-sdk = { git = "https://github.com/TJKDev1/achartengine" }
```

`run/Cargo.toml` takes the engine's core, the plugin host and its wasmtime runtime:

```toml
[package]
name = "run"
version = "0.1.0"
edition = "2024"

[dependencies]
achart-core = { git = "https://github.com/TJKDev1/achartengine" }
achart-host = { git = "https://github.com/TJKDev1/achartengine" }
achart-host-wasmtime = { git = "https://github.com/TJKDev1/achartengine" }
```

Cargo records the commit it fetched in `Cargo.lock`, so your build stays on that commit until you
run `cargo update`. The engine has no release yet and its API still changes, so an update may
need changes to your code.

## Write the plugin

A plugin's indicator is a graph node: it declares typed input and output ports, and the graph
calls it when its inputs change. A plain node gets each change as it happens (rows appended,
the last row updated, or rows replaced) and has to apply it to its outputs. The `Recompute`
trait saves that work: your indicator gets the whole input each time and returns the whole
output, and `Recomputed` wraps it into a node that sends on only the rows that changed. The cost
grows with the length of the input, which is fine for a first plugin.

The plugin has three parts. `SETTINGS` is its settings schema: a `column` to average and a
`period` from 1 to 500, with defaults and labels. The host checks a node's settings against it
before it starts the plugin, and an app will show it as a form. `moving_average` builds the node
from the settings the host sends. `compute_plugin!` exports that function to the host with the
plugin's id and its settings schema, and writes both into the module, where the host reads them
without running the plugin.

`MovingAverage` itself declares one input, which needs a time key and an `f64` column, and one
output with `time` and `sma`. Its `recompute` averages each window of `period` values and stamps
the average with the time of the window's last row, so the first `period - 1` rows have no
average. A row may have a missing value, and a window that holds one gets a missing average
instead of a wrong one.

Put this in `sma/src/lib.rs`:

```rust
//! A simple moving average as an AChartEngine plugin.

use achart_sdk::Settings;
use achart_sdk::core::{
    Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, DatasetError, NodeError,
    Recompute, Recomputed, Schema, Timestamp, Validity,
};
use achart_sdk::settings_schema::{Field, Group, SettingsSchema};

/// The settings the plugin takes: the column to average and the period.
const SETTINGS: SettingsSchema = SettingsSchema::new(&[Group::inputs(
    "Inputs",
    &[
        Field::column("column", "Source", "close", &[ColumnType::F64]),
        Field::int("period", "Period", 20, 1..=500, 1)
            .primary()
            .with_unit("bars"),
    ],
)]);

achart_sdk::compute_plugin!(moving_average, id = "example.sma", settings = SETTINGS);

/// Builds the plugin's node from its settings. An error refuses the settings.
fn moving_average(settings: &Settings) -> Result<Recomputed<MovingAverage>, String> {
    let column = settings.str("column")?.to_owned();
    // The host checks `period` against `SETTINGS`, but don't rely on it: `windows(0)` panics.
    let period = u16::try_from(settings.int("period")?)
        .ok()
        .filter(|period| (1..=500).contains(period))
        .ok_or("the period must be from 1 to 500")?;
    Ok(Recomputed::new(MovingAverage { column, period }))
}

/// The mean of the last `period` values of `column`, at the time of each window's last row.
#[derive(Debug)]
struct MovingAverage {
    column: String,
    period: u16,
}

impl Recompute for MovingAverage {
    fn inputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![ColumnSpec::new(self.column.as_str(), ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: vec![],
        }]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![Schema {
            columns: vec![
                ColumnSpec::new("time", ColumnType::Timestamp),
                ColumnSpec::new("sma", ColumnType::F64),
            ],
            key: Some(ColumnType::Timestamp),
            tags: vec![],
        }]
    }

    fn recompute(
        &mut self,
        _context: &mut Context<'_>,
        inputs: &[&Dataset],
    ) -> Result<Vec<Dataset>, NodeError> {
        let (times, values) = inputs
            .first()
            .and_then(|input| times_and_values(input, &self.column))
            .ok_or_else(|| NodeError {
                message: format!(
                    "the input has no time key or no f64 column `{}`",
                    self.column
                ),
            })?;
        let window = usize::from(self.period);
        let divisor = f64::from(self.period);
        // Summing `Option`s gives `None` if any is `None`, so a window with a gap has no average.
        let averages: Vec<Option<f64>> = values
            .windows(window)
            .map(|window| {
                window
                    .iter()
                    .copied()
                    .sum::<Option<f64>>()
                    .map(|sum| sum / divisor)
            })
            .collect();
        // `moving_average` refuses a period of 0, so `window - 1` can't underflow.
        let window_ends = times.get(window - 1..).unwrap_or_default();
        let dataset = averages_dataset(window_ends, &averages).map_err(|error| NodeError {
            message: error.to_string(),
        })?;
        Ok(vec![dataset])
    }
}

/// The time key of `input`, and the values of its `column`, with `None` for a missing value.
fn times_and_values<'a>(
    input: &'a Dataset,
    column: &str,
) -> Option<(&'a [Timestamp], Vec<Option<f64>>)> {
    let ColumnValues::Timestamp(times) = &input.key()?.values else {
        return None;
    };
    let column = input.column(column)?;
    let ColumnValues::F64(values) = &column.values else {
        return None;
    };
    let values = values
        .iter()
        .enumerate()
        .map(|(row, &value)| column.is_valid(row).then_some(value))
        .collect();
    Some((times, values))
}

/// The output dataset: `time` and `sma`, keyed by `time`. A missing average stores 0, which
/// the column marks as missing.
fn averages_dataset(
    times: &[Timestamp],
    averages: &[Option<f64>],
) -> Result<Dataset, DatasetError> {
    let values = averages.iter().map(|average| average.unwrap_or(0.0));
    let validity = Validity::from_bools(averages.iter().map(Option::is_some));
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times.to_vec())),
            Column::with_validity("sma", ColumnValues::F64(values.collect()), validity),
        ],
        Some("time"),
    )
}
```

Build the module from the `first-plugin` folder:

```sh
cargo build -p sma --release --target wasm32-unknown-unknown
```

The module is `target/wasm32-unknown-unknown/release/sma.wasm`.

## Run it in a graph

The program does what an app does with a plugin. `main` reads the plugin's manifest, which
lists the permissions the plugin asks for, and grants them. An app asks the user which to
approve first, and the host refuses any call the grants don't cover. This plugin asks for none.

`main` reads the plugin's settings schema, and `settings_with_period_3` takes its defaults, sets
the period to 3 and checks the result, as an app does with the values from its settings form.
`plugin_node` compiles the module with wasmtime and starts it as a `PluginNode`. The node gets
fuel, a budget of WebAssembly instructions for each request, and a memory limit, so a plugin
that loops forever or allocates without end fails instead of hanging the app.

`main` adds each node to the graph with a `NodeDescription`, the node's kind, settings and
settings version, from which a host can build the node again for a replay or an undo. The
plugin's settings are at its schema's version, and `Bars` has no schema, so it uses 1. `Bars` is
a source that holds eight bars and sends all of them as one `Change::Reset` each time it
updates. The fourth bar's close is missing, to show what the plugin does with a gap.

`main` then connects the output of `Bars` to the plugin's input and calls `graph.wake(bars)`,
which asks the graph to update `Bars` in the next step even though nothing feeds it. The step
updates `Bars` and then the plugin, whose input has changed. Last, `main` prints the plugin's
output.

Put this in `run/src/main.rs`:

```rust
//! Runs a moving-average plugin in a graph and prints its averages.
//!
//! Usage: `run <plugin.wasm>`

use std::error::Error;
use std::io::{self, Write};
use std::{env, fs};

use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Graph, Input, Node, NodeDescription, NodeError,
    Schema, Timestamp, Validity,
};
use achart_host::manifest::Role;
use achart_host::settings_schema::SettingsSchema;
use achart_host::{
    Grants, HostServices, Limits, Logs, PluginNode, Runtime, SettingsCodec, check_settings,
    read_manifest, read_settings_schema,
};
use achart_host_wasmtime::WasmtimeRuntime;

/// The fuel the plugin gets for each request: its budget of WebAssembly instructions.
const FUEL: u64 = 10_000_000;

/// The most memory the plugin may use: 64 MiB.
const MEMORY_BYTES: usize = 64 << 20;

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::args().nth(1).ok_or("usage: run <plugin.wasm>")?;
    let wasm = fs::read(&path)?;

    let manifest = read_manifest(&wasm)?;
    writeln!(
        io::stdout(),
        "{} asks for {:?}",
        manifest.id,
        manifest.permissions
    )?;
    // An app asks the user which of these permissions to approve. This program approves them all.
    let grants = Grants::new(&manifest, &manifest.permissions);
    let schema = read_settings_schema(&wasm)?.ok_or("the plugin declares no settings")?;
    let settings = settings_with_period_3(&schema)?;
    let plugin = plugin_node(&wasm, grants, &settings)?;

    let mut graph = Graph::new();
    // `Bars` has no settings schema, so its settings are at settings version 1.
    let bars = graph.add_node(Box::new(Bars::new()?), description("bars", Vec::new(), 1));
    let sma = graph.add_node(plugin, description(&manifest.id, settings, schema.version));
    graph.connect(bars.output(0), sma.input(0))?;

    graph.wake(bars);
    graph.step(Timestamp(0)).map_err(|errors| {
        let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
        messages.join("; ")
    })?;

    let averages = graph
        .output(sma.output(0))
        .ok_or("the plugin has no output")?;
    print_averages(averages)
}

/// The plugin's default settings with a period of 3, checked against its settings schema as a
/// host checks them.
fn settings_with_period_3(schema: &SettingsSchema) -> Result<Vec<u8>, Box<dyn Error>> {
    let settings = schema.defaults().with("period", 3_i64).encode()?;
    check_settings(schema, &settings)?;
    Ok(settings)
}

/// Starts the plugin in `wasm` on wasmtime with `grants` and `settings`, as a graph node.
fn plugin_node(
    wasm: &[u8],
    grants: Grants,
    settings: &[u8],
) -> Result<Box<dyn Node>, Box<dyn Error>> {
    let services = HostServices::new(Logs::new(), grants);
    let link = services.link();
    let runtime = WasmtimeRuntime::new()?;
    let module = runtime.load(wasm)?;
    let limits = Limits {
        // What starting the module may spend. The node then gives each request `FUEL` afresh.
        fuel: FUEL,
        memory_bytes: MEMORY_BYTES,
        // No wall-clock deadline: it would stop a slow machine at a different point than a fast
        // one, and fuel already stops a plugin that never returns.
        deadline_ticks: None,
    };
    let plugin = runtime.instantiate(&module, limits, services)?;
    let node = PluginNode::new(plugin, Role::Compute, settings, FUEL, link)?;
    Ok(Box::new(node))
}

/// What a host records about a node, so a replay or an undo can build it again: its kind, and
/// its settings at the settings version of the schema they were made for.
fn description(kind: &str, settings: Vec<u8>, settings_version: u32) -> NodeDescription {
    NodeDescription {
        kind: kind.to_owned(),
        settings,
        settings_version,
    }
}

/// Prints each row of `averages` as its time and its average.
fn print_averages(averages: &Dataset) -> Result<(), Box<dyn Error>> {
    let (Some(time), Some(sma)) = (averages.column("time"), averages.column("sma")) else {
        return Err("the output has no `time` or `sma` column".into());
    };
    let (ColumnValues::Timestamp(times), ColumnValues::F64(values)) = (&time.values, &sma.values)
    else {
        return Err("the output's columns have the wrong types".into());
    };
    let mut stdout = io::stdout().lock();
    for (row, (time, value)) in times.iter().zip(values).enumerate() {
        if sma.is_valid(row) {
            writeln!(stdout, "{} {value}", time.0)?;
        } else {
            writeln!(stdout, "{} missing", time.0)?;
        }
    }
    Ok(())
}

/// A source with eight bars, which it sends whole each time it updates.
#[derive(Debug)]
struct Bars {
    bars: Dataset,
}

impl Bars {
    fn new() -> Result<Self, Box<dyn Error>> {
        let times = (1..=8).map(Timestamp).collect();
        // The fourth close is missing: the 0 holds its place, and the validity marks it missing.
        let closes = vec![10.0, 11.0, 12.0, 0.0, 13.0, 14.0, 15.0, 16.0];
        let present = [true, true, true, false, true, true, true, true];
        let bars = Dataset::new(
            vec![
                Column::new("time", ColumnValues::Timestamp(times)),
                Column::with_validity(
                    "close",
                    ColumnValues::F64(closes),
                    Validity::from_bools(present),
                ),
            ],
            Some("time"),
        )?;
        Ok(Self { bars })
    }
}

impl Node for Bars {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.bars.schema()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![vec![Change::Reset(self.bars.clone())]])
    }
}
```

Run it with the path to the module:

```sh
cargo run -p run -- target/wasm32-unknown-unknown/release/sma.wasm
```

The first build of wasmtime can take a few minutes. The program prints the plugin's id and the
permissions it asks for, an empty list. Then it prints a time and an average for each window of
three bars, at the time of the window's last bar, so the first two bars have no line of their
own. The three windows that hold the missing close have no average:

```text
example.sma asks for []
3 11
4 missing
5 missing
6 missing
7 14
8 15
```

If you change the plugin, build the module again before you run the program.

## Ship a smaller module

A user downloads each plugin, and an app may bundle dozens, so the size of a release `.wasm` is
worth a look before you publish one. Three settings in your workspace's `Cargo.toml` decide most
of it, and they are yours to choose, since each one trades something away. #732 measured them on
an app's shell plugin, gzipped, after the engine stopped linking float formatting into plugins:

| Release profile | Gzipped | Change |
|---|---|---|
| `lto = "thin"`, `codegen-units = 1` | 160,895 bytes | |
| and `strip = "symbols"` | 152,249 bytes | −8.6 KB |
| and `opt-level = "s"`, `lto = "fat"` | 115,535 bytes | −36.7 KB more |
| or `opt-level = "z"`, `lto = "fat"` | 109,742 bytes | −42.5 KB more |

For example:

```toml
[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
strip = "symbols"
```

- **`strip`** removes the names section, which costs nothing at run time. A trap's backtrace then
  shows function indexes instead of names, so keep an unstripped build for debugging.
- **`opt-level`**: `"z"` gave the smallest gzipped module for the shell above. Which setting
  runs faster depends on the workload. Benchmark both `"s"` and `"z"` against your current
  release build on the charts your plugin handles. If it draws thousands of bars every frame,
  check the [frame budget](../adr/0070-performance-budgets.md). You can set `opt-level`
  for one package with `[profile.release.package.sma] opt-level = "z"`, which took the
  shell above from 196,610 to 167,955 bytes when it still linked float formatting.
- **`lto = "fat"`** links slower and gives a smaller module than `"thin"`.

`wasm-opt -Oz` from binaryen saved only 3 KB more on that shell.

A panic's message names its source file, and a dependency's file lives under `~/.cargo`, so a
release module holds your home directory's path. Cargo's `trim-paths` setting isn't stable yet,
so remap the paths when you build:

```sh
RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$HOME/.cargo=/cargo" \
  cargo build -p sma --release --target wasm32-unknown-unknown
```

rustc uses the last prefix that matches, so the longer one goes last. The engine's own scripts
do this in
[`scripts/wasm-paths.sh`](https://github.com/TJKDev1/achartengine/blob/main/scripts/wasm-paths.sh),
which also fails a build whose module still holds the path.

## Next steps

- `achart_sdk::ComputePlugin` answers the host's requests natively, so you can test the plugin
  without WebAssembly. The `testing` feature of `achart-host-wasmtime` builds the plugin for
  wasm32 in a test and checks that its outputs match the native node's to the bit.
  [`plugins/sma`](https://github.com/TJKDev1/achartengine/blob/main/plugins/sma) tests its node
  natively, and
  [`crates/achart-host-wasmtime/tests/plugins/sma.rs`](https://github.com/TJKDev1/achartengine/blob/main/crates/achart-host-wasmtime/tests/plugins/sma.rs)
  runs its wasm build beside the native node.
- A plugin that fetches prices asks for network access to its hosts, by adding
  `permissions = [achart_sdk::Permission::Net(&["api.example.com"])]` to `compute_plugin!`.
- A plugin that needs the time or random numbers takes them from the `Context` that `recompute`
  gets, never from the system, so a replay or a backtest gives the same output
  ([DESIGN §7](../DESIGN.md#7-determinism-d8)).
- [`achart-indicators`](https://github.com/TJKDev1/achartengine/blob/main/plugins/indicators) has the engine's own SMA and EMA, with column
  metadata passed through and more tests.
- [DESIGN §6](../DESIGN.md#6-plugin-model) explains roles, the graph and the update protocol,
  and [§8](../DESIGN.md#8-permissions-d9) the permissions a plugin can ask for.
