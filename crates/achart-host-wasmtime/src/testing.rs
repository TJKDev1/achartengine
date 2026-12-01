//! A harness for a plugin's tests: build the plugin for wasm32, run it on wasmtime as a graph
//! node, and check that it gives the same outputs as the native node it wraps.
//!
//! It needs the `testing` feature, so a plugin adds this crate as a dev-dependency with
//! `features = ["testing"]`. A test then builds the plugin with [`build_plugin!`], makes a node
//! of it with [`plugin_node`], and runs it beside its native build with [`compare`]. The test
//! plugins under `crates/achart-host-wasmtime/test-plugins` do this.
//!
//! [`build_plugin!`]: crate::build_plugin

use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use achart_core::{
    Change, Context, Dataset, Graph, Input, Node, NodeError, NodeId, Schema, Timestamp,
};
use achart_host::{HostCall, Limits, Plugin, PluginError, PluginNode, Runtime};

use crate::WasmtimeRuntime;

/// The target that plugins are built for.
const TARGET: &str = "wasm32-unknown-unknown";

/// Fuel for instantiating the plugin, which runs its start function, if it has one, before the
/// node sets the fuel for each request.
const START_FUEL: u64 = 1_000_000;

/// The seed of both graphs in [`compare`].
const SEED: u64 = 7;

/// Builds the plugin in the calling crate for wasm32 and returns its module, or builds the
/// package named by the argument instead.
///
/// It calls [`build`](crate::testing::build) with the `cargo` and the crate directory of the
/// crate that uses the macro.
#[macro_export]
macro_rules! build_plugin {
    () => {
        $crate::build_plugin!(env!("CARGO_PKG_NAME"))
    };
    ($package:expr) => {
        $crate::testing::build(env!("CARGO"), env!("CARGO_MANIFEST_DIR"), $package)
    };
}

/// Builds `package`, a `cdylib` in the workspace around `dir`, for `wasm32-unknown-unknown`
/// with `cargo`, and returns its module. Each package is built once per test run, with the
/// `dev` profile. The module is found by the package's name, so its library must keep that
/// name: no `[lib] name`.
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
    // Nothing panics while holding the lock, but a panic elsewhere in a test can't poison it
    // for the other tests either way.
    let mut built = BUILT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(wasm) = built.get(package) {
        return Ok(wasm.clone());
    }
    let target_dir = workspace_dir(cargo, dir)?.join("target/test-plugins");
    let status = Command::new(cargo)
        .args(["build", "--locked", "--target", TARGET, "-p", package])
        .arg("--target-dir")
        .arg(&target_dir)
        .current_dir(dir)
        .status()
        .map_err(|error| format!("couldn't run cargo: {error}"))?;
    if !status.success() {
        return Err(format!(
            "building `{package}` for {TARGET} failed; see cargo's output above"
        ));
    }
    let file = format!("{TARGET}/debug/{}.wasm", package.replace('-', "_"));
    let wasm = fs::read(target_dir.join(&file))
        .map_err(|error| format!("couldn't read {file}: {error}"))?;
    built.insert(package.into(), wasm.clone());
    Ok(wasm)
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
/// the plugin may use up to 64 MiB of memory. Host calls fail.
///
/// # Errors
///
/// If wasmtime can't load or start the module, or the plugin's Init fails.
pub fn plugin_node(wasm: &[u8], settings: &[u8], fuel: u64) -> Result<Box<dyn Node>, NodeError> {
    let runtime = WasmtimeRuntime::new().map_err(|error| node_error(&error))?;
    let module = runtime.load(wasm).map_err(|error| node_error(&error))?;
    let limits = Limits {
        fuel: START_FUEL,
        memory_bytes: 64 << 20,
        deadline_ticks: None,
    };
    let plugin = runtime
        .instantiate(&module, limits, NoHostCalls)
        .map_err(|error| node_error(&error))?;
    Ok(Box::new(PluginNode::new(plugin, settings, fuel)?))
}

fn node_error(error: &PluginError) -> NodeError {
    NodeError {
        message: error.to_string(),
    }
}

/// Fails every host call: the harness has no services to offer yet.
#[derive(Debug)]
struct NoHostCalls;

impl HostCall for NoHostCalls {
    fn host_call(&mut self, _: &mut dyn Plugin, _: u32, _: u32) -> Result<u64, PluginError> {
        Err(PluginError::Trap(
            "the test harness doesn't answer host calls".into(),
        ))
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
    if let Some(step) = steps.iter().position(|step| step.len() != inputs.len()) {
        return Err(format!(
            "step {step} has changes for {} inputs, but the node has {}",
            steps.get(step).map_or(0, Vec::len),
            inputs.len()
        ));
    }
    let mut native = Run::new(native, steps)?;
    let mut plugin = Run::new(plugin, steps)?;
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
struct Run {
    graph: Graph,
    sources: Vec<NodeId>,
    node: NodeId,
    outputs: usize,
}

impl Run {
    fn new(node: Box<dyn Node>, steps: &[Vec<Vec<Change>>]) -> Result<Self, String> {
        let inputs = node.inputs();
        let outputs = node.outputs().len();
        let mut graph = Graph::with_seed(SEED);
        let mut sources = Vec::with_capacity(inputs.len());
        for (port, required) in inputs.into_iter().enumerate() {
            let batches: VecDeque<_> = steps
                .iter()
                .map(|step| step.get(port).cloned().unwrap_or_default())
                .collect();
            // The source declares the schema of what it sends, which may have more columns
            // than the node needs.
            let schema = batches
                .iter()
                .flatten()
                .find_map(|change| match change {
                    Change::Reset(dataset) => Some(dataset.schema()),
                    Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => None,
                })
                .unwrap_or(required);
            sources.push(graph.add_node(Box::new(Script { schema, batches })));
        }
        let node = graph.add_node(node);
        for (port, source) in sources.iter().enumerate() {
            graph
                .connect(source.output(0), node.input(port))
                .map_err(|error| format!("input {port}: {error}"))?;
        }
        Ok(Self {
            graph,
            sources,
            node,
            outputs,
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
        (0..self.outputs)
            .map(|port| self.graph.output(self.node.output(port)))
            .collect()
    }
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
mod tests;
