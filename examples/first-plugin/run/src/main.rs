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
