//! Runs `achart-test-plugin-sma`, the native SMA built for wasm32, as a graph node beside the
//! native SMA, and checks that both give the same averages to the bit.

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

use crate::WasmtimeRuntime;

const PERIOD: u32 = 5;

/// Fuel for each request, far more than an SMA over 41 bars needs.
const FUEL: u64 = 10_000_000;

/// Builds the plugin once per test run. It gets its own target directory, because the
/// `cargo test` running this holds the lock on the workspace's.
fn sma_plugin() -> &'static [u8] {
    static WASM: OnceLock<Vec<u8>> = OnceLock::new();
    WASM.get_or_init(|| {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target_dir = workspace.join("target/test-plugins");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--locked", "-p", "achart-test-plugin-sma"])
            .args(["--target", "wasm32-unknown-unknown", "--target-dir"])
            .arg(&target_dir)
            .current_dir(&workspace)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "building the SMA plugin for wasm32-unknown-unknown failed; see cargo's output above"
        );
        let wasm = "wasm32-unknown-unknown/debug/achart_test_plugin_sma.wasm";
        std::fs::read(target_dir.join(wasm)).unwrap()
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
fn plugin_node(fuel: u64) -> Result<Box<dyn Node>, NodeError> {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(sma_plugin()).unwrap();
    let limits = Limits {
        // Enough for the start function, which runs before the node sets the fuel.
        fuel: 1_000_000,
        memory_bytes: 16 << 20,
        deadline_ticks: None,
    };
    let plugin = runtime.instantiate(&module, limits, NoHostCalls).unwrap();
    let node = PluginNode::new(plugin, &settings(PERIOD), fuel)?;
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
    let wasm_node = graph.add_node(plugin_node(FUEL).unwrap());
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
        plugin_node(100).unwrap_err().message,
        "plugin ran out of fuel",
        "100 fuel doesn't decode the Init request"
    );
}
