//! End-to-end tests of [`Context::update_again`] through `achart-sdk`, `achart-host`, and
//! `achart-host-wasmtime` (#459).

use std::fmt::Write;

use achart_abi::manifest::Role;
use achart_abi::{Response, SettingsCodec};
use achart_core::{
    Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input, Node,
    NodeDescription, NodeError, Rng, Schema, Timestamp,
};
use achart_host::{Grants, HostServices, NodeLink, Plugin, PluginError, PluginNode, Region};
use achart_sdk::{ComputePlugin, Settings};

use crate::testing::{Logs, node_without_manifest};

const FUEL: u64 = 1_000_000;

fn bars_schema() -> Schema {
    Schema {
        columns: vec![
            ColumnSpec::new("time", ColumnType::Timestamp),
            ColumnSpec::new("close", ColumnType::F64),
        ],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn bars(rows: &[(i64, f64)]) -> Dataset {
    Dataset::new(
        vec![
            Column::new(
                "time",
                ColumnValues::Timestamp(rows.iter().map(|&(t, _)| Timestamp(t)).collect()),
            ),
            Column::new(
                "close",
                ColumnValues::F64(rows.iter().map(|&(_, close)| close).collect()),
            ),
        ],
        Some("time"),
    )
    .unwrap()
}

fn closes(dataset: &Dataset) -> &[f64] {
    let ColumnValues::F64(values) = &dataset.column("close").unwrap().values else {
        panic!("close is f64");
    };
    values
}

/// A compute plugin node that doubles its input in chunks of `chunk` rows per step, sending a
/// reset first and then revises at the end (ADR 0037).
#[derive(Debug)]
struct ChunkedPluginNode {
    chunk: usize,
    done: usize,
}

impl Node for ChunkedPluginNode {
    fn inputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        let [input] = inputs else {
            panic!("ChunkedPluginNode has one input");
        };
        if context.starting_over() {
            self.done = 0;
        }
        let total = input.dataset.row_count();
        if self.done >= total {
            return Ok(vec![Vec::new()]);
        }
        let next_end = (self.done + self.chunk).min(total);
        let ColumnValues::Timestamp(times) = &input.dataset.column("time").unwrap().values else {
            panic!("time is timestamp");
        };
        let rows: Vec<(i64, f64)> = times[self.done..next_end]
            .iter()
            .zip(&closes(input.dataset)[self.done..next_end])
            .map(|(t, &close)| (t.0, close * 2.0))
            .collect();
        let slice = bars(&rows);
        let change = if self.done == 0 {
            Change::Reset(slice)
        } else {
            Change::Revise {
                rows: self.done..self.done,
                with: slice,
            }
        };
        self.done = next_end;
        if self.done < total {
            context.update_again();
        }
        Ok(vec![vec![change]])
    }
}

/// Adapts an in-process [`ComputePlugin`] to [`Plugin`] so `PluginNode` exercises the full
/// `achart-abi` encode/decode path against `achart-sdk`.
#[derive(Debug)]
struct InProcessPlugin {
    plugin: ComputePlugin,
    memory: Vec<u8>,
    fuel: u64,
}

impl InProcessPlugin {
    fn new(plugin: ComputePlugin) -> Self {
        Self {
            plugin,
            // Start past address 0, which `copy_in` treats as out-of-memory.
            memory: vec![0; 8],
            fuel: FUEL,
        }
    }
}

impl Plugin for InProcessPlugin {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        match name {
            "alloc" => {
                let len = usize::try_from(args[0]).unwrap();
                let ptr = u64::try_from(self.memory.len()).unwrap();
                self.memory.resize(self.memory.len() + len, 0);
                Ok(vec![ptr])
            }
            "free" => Ok(Vec::new()),
            "call" => {
                let ptr = usize::try_from(args[0]).unwrap();
                let len = usize::try_from(args[1]).unwrap();
                let request = self.memory[ptr..ptr + len].to_vec();
                let response = self.plugin.answer(&request);
                let out_ptr = u32::try_from(self.memory.len()).unwrap();
                let out_len = u32::try_from(response.len()).unwrap();
                self.memory.extend_from_slice(&response);
                Ok(vec![
                    Region {
                        ptr: out_ptr,
                        len: out_len,
                    }
                    .pack(),
                ])
            }
            other => Err(PluginError::NoSuchExport(other.into())),
        }
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        let start = usize::try_from(ptr).unwrap();
        let end = start + buffer.len();
        buffer.copy_from_slice(&self.memory[start..end]);
        Ok(())
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        let start = usize::try_from(ptr).unwrap();
        self.memory[start..start + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.fuel = fuel;
        Ok(())
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        Ok(self.fuel)
    }
}

/// Source sending 6 historical bars on start.
#[derive(Debug)]
struct HistorySource;

impl Node for HistorySource {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![bars_schema()]
    }

    fn update(
        &mut self,
        context: &mut Context<'_>,
        _inputs: &[Input<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        if !context.starting_over() {
            return Ok(vec![Vec::new()]);
        }
        let rows = bars(&[
            (1, 10.0),
            (2, 20.0),
            (3, 30.0),
            (4, 40.0),
            (5, 50.0),
            (6, 60.0),
        ]);
        Ok(vec![vec![Change::Reset(rows)]])
    }
}

fn describe(kind: &str) -> NodeDescription {
    NodeDescription {
        kind: kind.into(),
        settings: Vec::new(),
        settings_version: 1,
    }
}

fn make_sdk_plugin_node() -> Box<dyn Node> {
    let make = |settings: &Settings| {
        let chunk = usize::try_from(settings.int("chunk")?).unwrap();
        Ok(ChunkedPluginNode { chunk, done: 0 })
    };
    let settings = Settings::new().with("chunk", 2_i64).encode().unwrap();
    let plugin = InProcessPlugin::new(ComputePlugin::new(make));
    Box::new(PluginNode::new(plugin, Role::Compute, &settings, FUEL, NodeLink::default()).unwrap())
}

#[test]
fn sdk_compute_plugin_yields_chunked_history_across_three_steps_and_replays() {
    let mut factory = |description: &NodeDescription| -> Result<Box<dyn Node>, NodeError> {
        match description.kind.as_str() {
            "source" => Ok(Box::new(HistorySource)),
            "plugin" => Ok(make_sdk_plugin_node()),
            other => Err(NodeError {
                message: format!("unknown node {other}"),
            }),
        }
    };
    let mut graph = Graph::with_seed(7);
    let source = graph
        .add_described(describe("source"), &mut factory)
        .unwrap();
    let plugin = graph
        .add_described(describe("plugin"), &mut factory)
        .unwrap();
    graph.connect(source.output(0), plugin.input(0)).unwrap();

    let expected: &[(i64, bool, &[f64])] = &[
        (10, true, &[20.0, 40.0]),
        (20, true, &[20.0, 40.0, 60.0, 80.0]),
        (30, false, &[20.0, 40.0, 60.0, 80.0, 100.0, 120.0]),
        (40, false, &[20.0, 40.0, 60.0, 80.0, 100.0, 120.0]),
    ];
    for (index, &(now, waiting, want_closes)) in expected.iter().enumerate() {
        graph.step(Timestamp(now)).unwrap();
        assert_eq!(
            graph.feedback_waiting(),
            waiting,
            "waiting step {}",
            index + 1
        );
        assert_eq!(
            closes(graph.output(plugin.output(0)).unwrap()),
            want_closes,
            "closes step {}",
            index + 1
        );
        if index > 0 {
            let step = graph.journal().steps.last().unwrap();
            assert!(step.edits.is_empty(), "no host edits on step {}", index + 1);
            assert!(
                step.entries.is_empty(),
                "no journal entries on step {}",
                index + 1
            );
        }
    }

    let mut replayed = Graph::with_seed(graph.journal().seed);
    for step in &graph.journal().steps {
        replayed.replay(step, &mut factory).unwrap();
    }
    assert_eq!(
        replayed.outputs_hash(),
        graph.outputs_hash(),
        "replay reproduces the plugin's chunked outputs"
    );
    assert!(
        !replayed.feedback_waiting(),
        "replayed graph settled cleanly"
    );
}

/// Formats `bytes` as a WAT string literal (`\xx` per byte).
fn wat_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for byte in bytes {
        write!(&mut out, "\\{byte:02x}").unwrap();
    }
    out
}

/// Builds a WAT module that answers successive `call` invocations with `responses`, and traps
/// if called more times than `responses.len()`.
fn scripted_wat(responses: &[Vec<u8>]) -> String {
    let mut data_segments = String::new();
    let mut branches = String::new();
    let mut offset = 0x1000_usize;
    for (index, bytes) in responses.iter().enumerate() {
        writeln!(
            &mut data_segments,
            "  (data (i32.const {offset}) \"{}\")",
            wat_bytes(bytes)
        )
        .unwrap();
        let packed = Region {
            ptr: u32::try_from(offset).unwrap(),
            len: u32::try_from(bytes.len()).unwrap(),
        }
        .pack();
        writeln!(
            &mut branches,
            "    (if (i32.eq (local.get $n) (i32.const {index})) \
             (then (return (i64.const {packed}))))"
        )
        .unwrap();
        offset += bytes.len().max(1);
    }
    let heap_start = (offset + 64).max(0x4000);
    format!(
        r#"(module
  (memory (export "memory") 2)
  (global $turn (mut i32) (i32.const 0))
  (global $heap (mut i32) (i32.const {heap_start}))
{data_segments}
  (func (export "alloc") (param $len i32) (result i32)
    (local $ptr i32)
    (local.set $ptr (global.get $heap))
    (global.set $heap (i32.add (local.get $ptr) (local.get $len)))
    (local.get $ptr))
  (func (export "free") (param i32 i32))
  (func (export "call") (param i32 i32) (result i64)
    (local $n i32)
    (local.set $n (global.get $turn))
    (global.set $turn (i32.add (local.get $n) (i32.const 1)))
{branches}
    (unreachable)))"#
    )
}

fn chunked_wasm_responses() -> [Vec<u8>; 5] {
    let rng = Rng::new(1);
    let changes = |change: Change, update_again: bool| {
        Response::Changes {
            outputs: vec![vec![change]],
            rng: rng.clone(),
            update_again,
        }
        .encode()
        .unwrap()
    };
    [
        Response::Ports {
            inputs: Vec::new(),
            outputs: vec![bars_schema()],
            optional_inputs: Vec::new(),
        }
        .encode()
        .unwrap(),
        Response::Outputs(vec![bars_schema()]).encode().unwrap(),
        changes(Change::Reset(bars(&[(1, 10.0), (2, 20.0)])), true),
        changes(
            Change::Revise {
                rows: 2..2,
                with: bars(&[(3, 30.0), (4, 40.0)]),
            },
            true,
        ),
        changes(
            Change::Revise {
                rows: 4..4,
                with: bars(&[(5, 50.0)]),
            },
            false,
        ),
    ]
}

#[test]
fn wasmtime_plugin_runs_chunked_history_across_three_steps_and_stops() {
    let wat = scripted_wat(&chunked_wasm_responses());
    let services = HostServices::new(Logs::new(), Grants::default());
    let (node, _link) =
        node_without_manifest(wat.as_bytes(), Role::Compute, b"", FUEL, services).unwrap();

    let mut graph = Graph::with_seed(1);
    let id = graph.add_node(node, describe("wasm.chunked"));

    // A 4th step must not call the plugin (which traps on a 6th `call`).
    let expected: &[(i64, bool, &[f64])] = &[
        (10, true, &[10.0, 20.0]),
        (20, true, &[10.0, 20.0, 30.0, 40.0]),
        (30, false, &[10.0, 20.0, 30.0, 40.0, 50.0]),
        (40, false, &[10.0, 20.0, 30.0, 40.0, 50.0]),
    ];
    for (index, &(now, waiting, want_closes)) in expected.iter().enumerate() {
        graph.step(Timestamp(now)).unwrap();
        assert_eq!(
            graph.feedback_waiting(),
            waiting,
            "waiting step {}",
            index + 1
        );
        assert_eq!(
            closes(graph.output(id.output(0)).unwrap()),
            want_closes,
            "closes step {}",
            index + 1
        );
        if index > 0 {
            let recorded = &graph.journal().steps[index];
            assert!(
                recorded.edits.is_empty(),
                "step {} has no host edits",
                index + 1
            );
            assert!(
                recorded.entries.is_empty(),
                "step {} has no journal entries",
                index + 1
            );
        }
    }
}
