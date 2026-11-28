//! The dataflow graph: nodes with typed ports, wired output to input (DESIGN §6.2).
//!
//! The graph checks each connection when it is made, so a graph is always well typed and
//! acyclic. [`Graph::run`] recomputes every node in a stable order and caches its outputs. Sending
//! only the changes downstream is the update protocol's job (DESIGN §6.3), which comes later.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::dataset::Dataset;
use crate::schema::{Schema, SchemaMismatch};

/// A computation in the graph, such as a data source, a resampler or an indicator.
///
/// Plugins become nodes through the host. A node can also be any Rust type that implements
/// this trait.
pub trait Node: fmt::Debug {
    /// What each input port needs, in port order. The graph reads this once, when the node is
    /// added.
    fn inputs(&self) -> Vec<Schema>;

    /// What each output port produces, in port order. Read once, like [`inputs`](Self::inputs).
    fn outputs(&self) -> Vec<Schema>;

    /// Computes the outputs from the inputs, one dataset per port.
    ///
    /// `inputs` has one dataset per input port, each satisfying that port's schema. The node
    /// must return one dataset per output port, each satisfying that port's schema, or the run
    /// fails.
    ///
    /// # Errors
    ///
    /// Whatever the node finds wrong with its inputs or settings.
    fn run(&mut self, inputs: &[&Dataset]) -> Result<Vec<Dataset>, NodeError>;
}

/// Why a [`Node`] couldn't compute its outputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeError {
    /// What went wrong, for the user.
    pub message: String,
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for NodeError {}

/// Identifies a node in its [`Graph`]. Nodes are numbered from 0 in the order they were added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(usize);

impl NodeId {
    /// The node's output port number `port`.
    #[must_use]
    pub fn output(self, port: usize) -> OutputPort {
        OutputPort { node: self, port }
    }

    /// The node's input port number `port`.
    #[must_use]
    pub fn input(self, port: usize) -> InputPort {
        InputPort { node: self, port }
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node {}", self.0)
    }
}

/// An output port of a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputPort {
    /// The node.
    pub node: NodeId,
    /// The port's number, counting from 0.
    pub port: usize,
}

impl fmt::Display for OutputPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "output {} of {}", self.port, self.node)
    }
}

/// An input port of a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputPort {
    /// The node.
    pub node: NodeId,
    /// The port's number, counting from 0.
    pub port: usize,
}

impl fmt::Display for InputPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "input {} of {}", self.port, self.node)
    }
}

/// Nodes and the connections between their ports.
///
/// Each input port takes at most one connection. An output port can feed any number of inputs.
#[derive(Debug, Default)]
pub struct Graph {
    // These three run in parallel: entry `i` of each belongs to node `i`. `results` is kept
    // apart from `nodes` so `run` can lend one node out mutably while reading the others'
    // results.
    nodes: Vec<Box<dyn Node>>,
    ports: Vec<Ports>,
    results: Vec<Vec<Dataset>>,
}

impl Graph {
    /// Creates an empty graph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `node`, unconnected, and returns its id.
    pub fn add_node(&mut self, node: Box<dyn Node>) -> NodeId {
        let id = NodeId(self.nodes.len());
        let inputs = node.inputs();
        self.ports.push(Ports {
            sources: vec![None; inputs.len()],
            inputs,
            outputs: node.outputs(),
        });
        self.nodes.push(node);
        self.results.push(Vec::new());
        id
    }

    /// Feeds output port `from` into input port `to`.
    ///
    /// # Errors
    ///
    /// The checks run in this order, and the first failure is returned:
    ///
    /// 1. either port doesn't exist,
    /// 2. `to` is already connected,
    /// 3. the output's schema doesn't satisfy the input's,
    /// 4. the connection would close a cycle.
    pub fn connect(&mut self, from: OutputPort, to: InputPort) -> Result<(), ConnectError> {
        let produced = self
            .output_schema(from)
            .ok_or(ConnectError::NoSuchOutput { output: from })?;
        let (required, current) = self
            .input_slot(to)
            .ok_or(ConnectError::NoSuchInput { input: to })?;
        if current.is_some() {
            return Err(ConnectError::InputTaken { input: to });
        }
        produced
            .satisfies(required)
            .map_err(|mismatch| ConnectError::Mismatch { from, to, mismatch })?;
        // If `to`'s node already feeds `from`'s node, this connection would close a loop.
        if self.reaches(to.node, from.node) {
            return Err(ConnectError::Cycle { from, to });
        }
        if let Some(slot) = self
            .ports
            .get_mut(to.node.0)
            .and_then(|ports| ports.sources.get_mut(to.port))
        {
            *slot = Some(from);
        }
        Ok(())
    }

    /// Removes the connection into input port `port`, and returns the output port that fed it.
    ///
    /// `None` if the port doesn't exist or wasn't connected.
    pub fn disconnect(&mut self, port: InputPort) -> Option<OutputPort> {
        self.ports
            .get_mut(port.node.0)?
            .sources
            .get_mut(port.port)?
            .take()
    }

    /// The order [`run`](Self::run) visits the nodes in.
    ///
    /// Every node comes after the nodes feeding it. Among nodes that are ready at the same
    /// time, the one added first goes first, so the same graph always gives the same order.
    #[must_use]
    pub fn order(&self) -> Vec<NodeId> {
        let downstream = self.downstream();
        let mut waiting_on: Vec<usize> = self
            .ports
            .iter()
            .map(|ports| ports.sources.iter().flatten().count())
            .collect();
        // A BTreeSet hands out the lowest ready id first, which is what makes the order stable.
        let mut ready: BTreeSet<NodeId> = (0..self.nodes.len())
            .filter(|&node| waiting_on.get(node) == Some(&0))
            .map(NodeId)
            .collect();
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(node) = ready.pop_first() {
            order.push(node);
            for &next in downstream.get(node.0).into_iter().flatten() {
                let Some(count) = waiting_on.get_mut(next.0) else {
                    continue;
                };
                // Queue `next` when its last input arrives. Checking for 1 before counting down,
                // rather than for 0 after, means a node is never queued twice, so a wrong count
                // can't make this loop forever.
                if *count == 1 {
                    ready.insert(next);
                }
                *count = count.saturating_sub(1);
            }
        }
        order
    }

    /// Runs every node in [`order`](Self::order) and caches its outputs.
    ///
    /// Every node reruns from its full inputs, even if nothing changed.
    ///
    /// # Errors
    ///
    /// Nothing runs if an input port is unconnected. If a node fails, or its outputs don't
    /// match its declared schemas, the run stops there. Nodes before it keep their new outputs,
    /// and the failed node and the nodes after it lose theirs.
    pub fn run(&mut self) -> Result<(), RunError> {
        if let Some(input) = self.first_unconnected_input() {
            return Err(RunError::InputNotConnected { input });
        }
        let order = self.order();
        for (step, &id) in order.iter().enumerate() {
            if let Err(error) = self.run_node(id) {
                self.clear_results(order.get(step..).unwrap_or_default());
                return Err(error);
            }
        }
        Ok(())
    }

    /// The dataset that output port `port` produced in the last [`run`](Self::run).
    ///
    /// `None` if the port doesn't exist or its node hasn't run yet.
    #[must_use]
    pub fn output(&self, port: OutputPort) -> Option<&Dataset> {
        self.results.get(port.node.0)?.get(port.port)
    }

    fn run_node(&mut self, id: NodeId) -> Result<(), RunError> {
        let (Some(node), Some(ports)) = (self.nodes.get_mut(id.0), self.ports.get(id.0)) else {
            // Can't happen: `order` only returns nodes in the graph.
            return Ok(());
        };
        let inputs = gather_inputs(id, ports, &self.results)?;
        let outputs = node
            .run(&inputs)
            .map_err(|error| RunError::Node { node: id, error })?;
        check_outputs(id, &ports.outputs, &outputs)?;
        if let Some(results) = self.results.get_mut(id.0) {
            *results = outputs;
        }
        Ok(())
    }

    fn clear_results(&mut self, nodes: &[NodeId]) {
        for id in nodes {
            if let Some(results) = self.results.get_mut(id.0) {
                results.clear();
            }
        }
    }

    fn output_schema(&self, port: OutputPort) -> Option<&Schema> {
        self.ports.get(port.node.0)?.outputs.get(port.port)
    }

    /// The schema input `port` needs, and what feeds it now.
    fn input_slot(&self, port: InputPort) -> Option<(&Schema, Option<OutputPort>)> {
        let ports = self.ports.get(port.node.0)?;
        Some((ports.inputs.get(port.port)?, *ports.sources.get(port.port)?))
    }

    /// For each node, the nodes its outputs feed, once per connection.
    fn downstream(&self) -> Vec<Vec<NodeId>> {
        let mut downstream = vec![Vec::new(); self.nodes.len()];
        for (node, ports) in self.ports.iter().enumerate() {
            for from in ports.sources.iter().flatten() {
                if let Some(fed) = downstream.get_mut(from.node.0) {
                    fed.push(NodeId(node));
                }
            }
        }
        downstream
    }

    /// Whether `target` is `start` or downstream of it.
    fn reaches(&self, start: NodeId, target: NodeId) -> bool {
        let downstream = self.downstream();
        let mut visited = vec![false; self.nodes.len()];
        let mut stack = vec![start];
        while let Some(node) = stack.pop() {
            if node == target {
                return true;
            }
            if let Some(seen) = visited.get_mut(node.0)
                && !*seen
            {
                *seen = true;
                stack.extend(downstream.get(node.0).into_iter().flatten());
            }
        }
        false
    }

    fn first_unconnected_input(&self) -> Option<InputPort> {
        self.ports.iter().enumerate().find_map(|(node, ports)| {
            let port = ports.sources.iter().position(Option::is_none)?;
            Some(NodeId(node).input(port))
        })
    }
}

/// Why [`Graph::connect`] refused a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectError {
    /// The output port doesn't exist.
    NoSuchOutput {
        /// The port asked for.
        output: OutputPort,
    },
    /// The input port doesn't exist.
    NoSuchInput {
        /// The port asked for.
        input: InputPort,
    },
    /// The input port already has a connection.
    InputTaken {
        /// The input that already has a source.
        input: InputPort,
    },
    /// The output doesn't produce what the input needs.
    Mismatch {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
        /// What is missing or has the wrong type.
        mismatch: SchemaMismatch,
    },
    /// The input's node already feeds the output's node, directly or through others.
    Cycle {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
    },
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchOutput { output } => write!(f, "there is no {output}"),
            Self::NoSuchInput { input } => write!(f, "there is no {input}"),
            Self::InputTaken { input } => write!(f, "{input} is already connected"),
            Self::Mismatch { from, to, mismatch } => {
                write!(f, "can't feed {from} into {to}: the output {mismatch}")
            }
            Self::Cycle { from, to } => {
                write!(f, "feeding {from} into {to} would make a cycle")
            }
        }
    }
}

impl core::error::Error for ConnectError {}

/// Why [`Graph::run`] stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// An input port has no connection, so its node has nothing to read.
    InputNotConnected {
        /// The first unconnected port.
        input: InputPort,
    },
    /// A node returned an error.
    Node {
        /// The node that failed.
        node: NodeId,
        /// What the node reported.
        error: NodeError,
    },
    /// A node returned a different number of datasets than it has output ports.
    WrongOutputCount {
        /// The node that returned them.
        node: NodeId,
        /// Number of output ports.
        expected: usize,
        /// Number of datasets returned.
        found: usize,
    },
    /// A node's output doesn't match the schema it declared for that port.
    OutputMismatch {
        /// The output that doesn't match.
        output: OutputPort,
        /// What is missing or has the wrong type.
        mismatch: SchemaMismatch,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputNotConnected { input } => write!(f, "{input} is not connected"),
            Self::Node { node, error } => write!(f, "{node} failed: {error}"),
            Self::WrongOutputCount {
                node,
                expected,
                found,
            } => write!(
                f,
                "{node} returned {found} datasets for {expected} output ports"
            ),
            Self::OutputMismatch { output, mismatch } => {
                write!(
                    f,
                    "{output} doesn't match its declared schema: it {mismatch}"
                )
            }
        }
    }
}

impl core::error::Error for RunError {}

/// A node's input and output schemas, read when it was added, and the connection feeding each
/// input.
#[derive(Debug)]
struct Ports {
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    /// One entry per input port: the output port feeding it, if any.
    sources: Vec<Option<OutputPort>>,
}

/// The datasets feeding node `id`, one per input port in port order.
///
/// A port whose source has no result is reported as not connected. `run` never lets that happen,
/// but skipping the port would shift the later inputs into the wrong ports.
fn gather_inputs<'a>(
    id: NodeId,
    ports: &Ports,
    results: &'a [Vec<Dataset>],
) -> Result<Vec<&'a Dataset>, RunError> {
    ports
        .sources
        .iter()
        .enumerate()
        .map(|(port, source)| {
            source
                .and_then(|from| results.get(from.node.0)?.get(from.port))
                .ok_or(RunError::InputNotConnected {
                    input: id.input(port),
                })
        })
        .collect()
}

fn check_outputs(node: NodeId, declared: &[Schema], outputs: &[Dataset]) -> Result<(), RunError> {
    if outputs.len() != declared.len() {
        return Err(RunError::WrongOutputCount {
            node,
            expected: declared.len(),
            found: outputs.len(),
        });
    }
    for (port, (dataset, schema)) in outputs.iter().zip(declared).enumerate() {
        dataset
            .schema()
            .satisfies(schema)
            .map_err(|mismatch| RunError::OutputMismatch {
                output: node.output(port),
                mismatch,
            })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
