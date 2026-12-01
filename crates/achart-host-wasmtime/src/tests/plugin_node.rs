//! Runs the test plugins, native nodes built for wasm32 with `achart-sdk`, as graph nodes, and
//! checks that they give the native nodes' results to the bit: the SMA's averages, and the
//! random walk's bars, which come from the node's random numbers.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use achart_core::{
    Change, Column, ColumnValues, Context, Dataset, Graph, Input, Node, NodeError, NodeId,
    Recomputed, Schema, Timestamp,
};
use achart_host::{HostCall, Limits, Plugin, PluginError, PluginNode, Runtime};
use achart_indicators::Sma;
use achart_sources::RandomWalk;

use crate::WasmtimeRuntime;

const PERIOD: u32 = 5;

/// Fuel for each request, far more than an SMA over 41 bars needs.
const FUEL: u64 = 10_000_000;

/// The test plugins' modules.
struct TestPlugins {
    sma: Vec<u8>,
    random_walk: Vec<u8>,
}

/// Builds the test plugins once per test run. They get their own target directory, because the
/// `cargo test` running this holds the lock on the workspace's.
fn test_plugins() -> &'static TestPlugins {
    static PLUGINS: OnceLock<TestPlugins> = OnceLock::new();
    PLUGINS.get_or_init(|| {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target_dir = workspace.join("target/test-plugins");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--locked"])
            .args(["-p", "achart-test-plugin-sma"])
            .args(["-p", "achart-test-plugin-random-walk"])
            .args(["--target", "wasm32-unknown-unknown", "--target-dir"])
            .arg(&target_dir)
            .current_dir(&workspace)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "building the test plugins for wasm32-unknown-unknown failed; see cargo's output above"
        );
        let read = |name: &str| {
            let wasm = format!("wasm32-unknown-unknown/debug/achart_test_plugin_{name}.wasm");
            std::fs::read(target_dir.join(wasm)).unwrap()
        };
        TestPlugins {
            sma: read("sma"),
            random_walk: read("random_walk"),
        }
    })
}

/// The SMA's settings: the period as a little-endian `u32`, then the column's name.
fn settings(period: u32) -> Vec<u8> {
    let mut settings = period.to_le_bytes().to_vec();
    settings.extend_from_slice(b"close");
    settings
}

/// A compute plugin makes no host calls.
#[derive(Debug)]
struct NoHostCalls;

impl HostCall for NoHostCalls {
    fn host_call(&mut self, _: &mut dyn Plugin, _: u32, _: u32) -> Result<u64, PluginError> {
        Err(PluginError::Trap(
            "compute plugins have no host calls".into(),
        ))
    }
}

/// The SMA plugin as a node that gives each request `fuel`.
fn sma_node(fuel: u64) -> Result<Box<dyn Node>, NodeError> {
    plugin_node(&test_plugins().sma, &settings(PERIOD), fuel)
}

/// The plugin in `wasm` as a node with `settings`, which gives each request `fuel`.
fn plugin_node(wasm: &[u8], settings: &[u8], fuel: u64) -> Result<Box<dyn Node>, NodeError> {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(wasm).unwrap();
    let limits = Limits {
        // Enough for the start function, which runs before the node sets the fuel.
        fuel: 1_000_000,
        memory_bytes: 16 << 20,
        deadline_ticks: None,
    };
    let plugin = runtime.instantiate(&module, limits, NoHostCalls).unwrap();
    let node = PluginNode::new(plugin, settings, fuel)?;
    Ok(Box::new(node))
}

/// Bars at `times` with closes that don't add up exactly in binary, so a difference in the
/// order of additions would show in the last bits.
fn bars(times: Range<i64>) -> Dataset {
    let closes = times
        .clone()
        .map(|t| 100.0 + f64::from(i32::try_from(t).unwrap()) / 7.0)
        .collect();
    dataset(times.map(Timestamp).collect(), closes)
}

fn dataset(times: Vec<Timestamp>, closes: Vec<f64>) -> Dataset {
    let columns = vec![
        Column::new("time", ColumnValues::Timestamp(times)),
        Column::new("close", ColumnValues::F64(closes)),
    ];
    Dataset::new(columns, Some("time")).unwrap()
}

/// Every kind of change: a reset, appends, a forming bar and a late correction.
fn batches() -> Vec<Vec<Change>> {
    let forming = dataset(vec![Timestamp(40)], vec![123.456]);
    vec![
        vec![Change::Reset(bars(0..30))],
        vec![Change::Append(bars(30..31))],
        vec![Change::Append(bars(31..40)), Change::Append(bars(40..41))],
        vec![Change::UpdateLast(forming)],
        vec![Change::Revise {
            rows: 10..12,
            with: bars(10..13),
        }],
        vec![Change::Reset(bars(5..12))],
        vec![Change::Append(bars(12..20))],
    ]
}

/// Sends one batch of changes each time it updates.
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

/// The SMA's output: its times, and its averages as bits, so `-0.0` and `0.0` differ.
fn bits(graph: &Graph, node: NodeId) -> (Vec<Timestamp>, Vec<u64>) {
    let output = graph.output(node.output(0)).unwrap();
    let Some(ColumnValues::Timestamp(times)) = output.key().map(|key| &key.values) else {
        panic!("the SMA's output is keyed by time");
    };
    let Some(ColumnValues::F64(averages)) = output.column("sma").map(|c| &c.values) else {
        panic!("the SMA's output has `sma`");
    };
    (
        times.clone(),
        averages.iter().map(|sma| sma.to_bits()).collect(),
    )
}

#[test]
fn the_wasm_sma_matches_the_native_one_to_the_bit() {
    let batches = batches();
    let steps = batches.len();
    let mut graph = Graph::new();
    let source = graph.add_node(Box::new(Script {
        schema: bars(0..1).schema(),
        batches: batches.into(),
    }));
    let native_node = graph.add_node(Box::new(Recomputed::new(
        Sma::new("close", PERIOD).unwrap(),
    )));
    let wasm_node = graph.add_node(sma_node(FUEL).unwrap());
    for node in [native_node, wasm_node] {
        graph.connect(source.output(0), node.input(0)).unwrap();
    }
    for step in 0..steps {
        graph.wake(source);
        graph.step(Timestamp(0)).unwrap();
        let (times, averages) = bits(&graph, native_node);
        assert!(!times.is_empty(), "step {step}: the SMA has averages");
        assert_eq!(bits(&graph, wasm_node), (times, averages), "step {step}");
    }
}

#[test]
fn a_plugin_out_of_fuel_fails_with_the_runtimes_error() {
    assert_eq!(
        sma_node(100).unwrap_err().message,
        "plugin ran out of fuel",
        "100 fuel doesn't decode the Init request"
    );
}

#[test]
fn the_wasm_random_walk_draws_the_native_ones_numbers() {
    const SEED: u64 = 7;
    let mut settings = 100.0_f64.to_le_bytes().to_vec();
    settings.extend_from_slice(&0.05_f64.to_le_bytes());
    let walks: [Box<dyn Node>; 2] = [
        Box::new(RandomWalk::new(100.0, 0.05).unwrap()),
        plugin_node(&test_plugins().random_walk, &settings, FUEL).unwrap(),
    ];
    // Each walk is the first node of its own graph, so both draw from the same stream.
    let graphs = walks.map(|walk| {
        let mut graph = Graph::with_seed(SEED);
        let node = graph.add_node(walk);
        for time in 1..=5 {
            graph.wake(node);
            graph.step(Timestamp(time)).unwrap();
        }
        (graph, node)
    });
    let [(native, native_node), (wasm, wasm_node)] = &graphs;
    assert_eq!(
        wasm.output(wasm_node.output(0)),
        native.output(native_node.output(0)),
        "the plugin's bars equal the native bars"
    );
    assert_eq!(
        wasm.outputs_hash(),
        native.outputs_hash(),
        "the hashes match, so the bars agree to the bit"
    );
    let bars = native.output(native_node.output(0)).unwrap();
    assert_eq!(
        bars.row_count(),
        5,
        "five steps give five bars, so the equal outputs above aren't both empty"
    );
}
