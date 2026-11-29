//! The dataflow graph: nodes with typed ports, wired output to input (DESIGN §6.2), and the
//! scheduler that sends each node the changes on its inputs (DESIGN §6.3).
//!
//! The graph checks each connection when it is made, so a graph is always well typed and
//! acyclic. [`Graph::step`] updates the nodes that have something new, in a stable order, and
//! keeps the latest dataset on every output.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::{fmt, mem};

use crate::change::Change;
use crate::dataset::{Dataset, EditError};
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

    /// Brings the outputs up to date with the inputs.
    ///
    /// [`Graph::step`] calls this when an input has changed or the node was
    /// [woken](Graph::wake). `inputs` has one entry per input port, each satisfying that port's
    /// schema. The node returns one list of changes per output port, oldest first. An empty
    /// list means the port didn't change, and its consumers aren't woken. Neither are they for
    /// an append of no rows or a revise of no rows with no rows: the graph checks those, then
    /// drops them.
    ///
    /// A port's first change must be a [`Change::Reset`]. A node gets a reset on every input,
    /// in place of the changes, when it is new, when one of its inputs was rewired, when it
    /// failed its last update, and when it had to wait for an input. It should answer with a
    /// reset on every output. The graph doesn't check this: changes that fit the old output
    /// are applied to it.
    ///
    /// # Errors
    ///
    /// Whatever the node finds wrong with its inputs or settings.
    fn update(&mut self, inputs: &[Input<'_>]) -> Result<Vec<Vec<Change>>, NodeError>;
}

/// What a node gets on one input port when it updates.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    /// The whole input, with `changes` already applied.
    pub dataset: &'a Dataset,
    /// What changed since the node last updated, oldest first. Empty if this input didn't
    /// change.
    pub changes: &'a [Change],
}

/// Why a [`Node`] couldn't update its outputs.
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
    // These four run in parallel: entry `i` of each belongs to node `i`. They are kept apart so
    // `step` can borrow one node mutably while it reads every node's ports and outputs.
    /// The nodes, in the order they were added.
    nodes: Vec<Box<dyn Node>>,
    /// Each node's schemas and connections.
    ports: Vec<Ports>,
    /// One entry per output port: its dataset, or `None` until the node's first reset.
    outputs: Vec<Vec<Option<Dataset>>>,
    /// What each node has waiting for its next update.
    inboxes: Vec<Inbox>,
}

impl Graph {
    /// Creates an empty graph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `node`, unconnected, and returns its id. The node updates in the next
    /// [`step`](Self::step) that it can, so a source produces its first data then.
    pub fn add_node(&mut self, node: Box<dyn Node>) -> NodeId {
        let id = NodeId(self.nodes.len());
        let inputs = node.inputs();
        let outputs = node.outputs();
        self.inboxes.push(Inbox::new(inputs.len()));
        self.outputs.push(vec![None; outputs.len()]);
        self.ports.push(Ports {
            sources: vec![None; inputs.len()],
            consumers: vec![Vec::new(); outputs.len()],
            inputs,
            outputs,
        });
        self.nodes.push(node);
        id
    }

    /// Feeds output port `from` into input port `to`.
    ///
    /// `to`'s node then updates in the next step, with a reset on every input.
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
        if let Some(consumers) = self
            .ports
            .get_mut(from.node.0)
            .and_then(|ports| ports.consumers.get_mut(from.port))
        {
            consumers.push(to);
        }
        if let Some(inbox) = self.inboxes.get_mut(to.node.0) {
            inbox.rewired();
        }
        Ok(())
    }

    /// Removes the connection into input port `port`, and returns the output port that fed it.
    ///
    /// The node waits from then on, until the port is connected again. Its outputs keep their
    /// last datasets meanwhile, so its consumers keep working from them. `None` if the port
    /// doesn't exist or wasn't connected.
    pub fn disconnect(&mut self, port: InputPort) -> Option<OutputPort> {
        let from = self
            .ports
            .get_mut(port.node.0)?
            .sources
            .get_mut(port.port)?
            .take()?;
        if let Some(consumers) = self
            .ports
            .get_mut(from.node.0)
            .and_then(|ports| ports.consumers.get_mut(from.port))
        {
            consumers.retain(|&consumer| consumer != port);
        }
        Some(from)
    }

    /// Asks `node` to update in the next [`step`](Self::step), even if its inputs haven't
    /// changed.
    ///
    /// The host wakes a source when it has new data, and any node whose settings changed.
    /// Returns `false` if there is no such node.
    pub fn wake(&mut self, node: NodeId) -> bool {
        let Some(inbox) = self.inboxes.get_mut(node.0) else {
            return false;
        };
        inbox.woken = true;
        true
    }

    /// The order [`step`](Self::step) visits the nodes in.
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
                // Queue `next` when this was its last unmet input. Checking before the decrement
                // means a node can't be queued twice, even if the count is ever wrong.
                if *count == 1 {
                    ready.insert(next);
                }
                *count = count.saturating_sub(1);
            }
        }
        order
    }

    /// Updates every node that was woken or has changes on its inputs, in
    /// [`order`](Self::order).
    ///
    /// A node's changes reach its consumers in the same step, because they come later in the
    /// order. A node waits, without an error, while an input is unconnected or its source has
    /// produced nothing yet. [`Node::update`] says when a node gets resets instead of changes.
    ///
    /// # Errors
    ///
    /// Every node that failed, in the order they ran. One failure doesn't stop the others.
    ///
    /// A failed node's outputs keep the changes it returned before the bad one, and its
    /// consumers get those same changes, so every cached dataset matches what was sent
    /// downstream. A node with several outputs can be left with some ports changed and others
    /// not. It stays that way until the node updates again, which the graph doesn't schedule:
    /// it happens when an input changes or the host wakes the node.
    pub fn step(&mut self) -> Result<(), Vec<RunError>> {
        let mut errors = Vec::new();
        for id in self.order() {
            if !self.inboxes.get(id.0).is_some_and(Inbox::is_due) {
                continue;
            }
            let result = match self.update_node(id) {
                Update::Waiting => {
                    self.wait_for_reset(id);
                    continue;
                }
                Update::Ran(result) => result,
            };
            let published = result
                .map_err(|error| RunError::Node { node: id, error })
                .and_then(|produced| self.publish(id, produced));
            if let Err(error) = published {
                self.wait_for_reset(id);
                errors.push(error);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// The dataset on output port `port`.
    ///
    /// `None` if the port doesn't exist or its node hasn't sent a reset on it yet.
    #[must_use]
    pub fn output(&self, port: OutputPort) -> Option<&Dataset> {
        self.outputs.get(port.node.0)?.get(port.port)?.as_ref()
    }

    /// Calls node `id`'s [`Node::update`] with the changes queued on its inputs, or resets if
    /// it needs them. Doesn't call the node if an input has nothing to read yet.
    fn update_node(&mut self, id: NodeId) -> Update {
        let Self {
            nodes,
            ports,
            outputs,
            inboxes,
        } = self;
        let Some(datasets) = ports
            .get(id.0)
            .and_then(|ports| input_datasets(ports, outputs))
        else {
            return Update::Waiting;
        };
        let (Some(node), Some(inbox)) = (nodes.get_mut(id.0), inboxes.get_mut(id.0)) else {
            return Update::Waiting;
        };
        // Drained even when resets replace them, so stale changes can't reach a later update.
        let queued: Vec<Vec<Change>> = inbox.changes.iter_mut().map(mem::take).collect();
        let sent = if inbox.needs_reset {
            datasets
                .iter()
                .map(|&dataset| vec![Change::Reset(dataset.clone())])
                .collect()
        } else {
            queued
        };
        inbox.woken = false;
        inbox.needs_reset = false;
        let inputs: Vec<Input<'_>> = datasets
            .iter()
            .zip(&sent)
            .map(|(&dataset, port_changes)| Input {
                dataset,
                changes: port_changes,
            })
            .collect();
        Update::Ran(node.update(&inputs))
    }

    /// Applies what node `id` returned to its outputs, and queues it for their consumers.
    fn publish(&mut self, id: NodeId, produced: Vec<Vec<Change>>) -> Result<(), RunError> {
        let expected = self.ports.get(id.0).map_or(0, |ports| ports.outputs.len());
        if produced.len() != expected {
            return Err(RunError::WrongOutputCount {
                node: id,
                expected,
                found: produced.len(),
            });
        }
        for (port, changes) in produced.into_iter().enumerate() {
            for change in changes {
                self.publish_change(id.output(port), &change)?;
            }
        }
        Ok(())
    }

    /// Checks `change` against `output`'s declared schema, applies it to the cached dataset and
    /// queues it for the consumers.
    ///
    /// A change that alters nothing, such as an append of no rows, is still checked but not
    /// queued, so it doesn't wake the consumers (#74).
    fn publish_change(&mut self, output: OutputPort, change: &Change) -> Result<(), RunError> {
        if let (Change::Reset(dataset), Some(declared)) = (change, self.output_schema(output)) {
            dataset
                .schema()
                .satisfies(declared)
                .map_err(|mismatch| RunError::OutputMismatch { output, mismatch })?;
        }
        self.apply_to_output(output, change)?;
        if !change.changes_nothing() {
            self.queue_for_consumers(output, change);
        }
        Ok(())
    }

    fn apply_to_output(&mut self, output: OutputPort, change: &Change) -> Result<(), RunError> {
        let Some(slot) = self
            .outputs
            .get_mut(output.node.0)
            .and_then(|slots| slots.get_mut(output.port))
        else {
            // Can't happen: `publish` checked that the node has this many output ports.
            return Ok(());
        };
        match slot {
            Some(current) => change
                .apply(current)
                .map_err(|error| RunError::Edit { output, error }),
            None => match change {
                Change::Reset(dataset) => {
                    *slot = Some(dataset.clone());
                    Ok(())
                }
                Change::Append(_) | Change::UpdateLast(_) | Change::Revise { .. } => {
                    Err(RunError::MissingReset { output })
                }
            },
        }
    }

    fn queue_for_consumers(&mut self, output: OutputPort, change: &Change) {
        let consumers = self
            .ports
            .get(output.node.0)
            .and_then(|ports| ports.consumers.get(output.port));
        for consumer in consumers.into_iter().flatten() {
            if let Some(queued) = self
                .inboxes
                .get_mut(consumer.node.0)
                .and_then(|inbox| inbox.changes.get_mut(consumer.port))
            {
                queued.push(change.clone());
            }
        }
    }

    /// Drops what node `id` has queued, and gives it resets on its next update.
    fn wait_for_reset(&mut self, id: NodeId) {
        if let Some(inbox) = self.inboxes.get_mut(id.0) {
            inbox.wait_for_reset();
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
        self.ports
            .iter()
            .map(|ports| {
                ports
                    .consumers
                    .iter()
                    .flatten()
                    .map(|input| input.node)
                    .collect()
            })
            .collect()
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

/// Why a node failed in [`Graph::step`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// A node returned an error.
    Node {
        /// The node that failed.
        node: NodeId,
        /// What the node reported.
        error: NodeError,
    },
    /// A node returned a different number of change lists than it has output ports.
    WrongOutputCount {
        /// The node that returned them.
        node: NodeId,
        /// Number of output ports.
        expected: usize,
        /// Number of change lists returned.
        found: usize,
    },
    /// A node reset an output to a dataset that doesn't match the schema it declared for it.
    OutputMismatch {
        /// The output that doesn't match.
        output: OutputPort,
        /// What is missing or has the wrong type.
        mismatch: SchemaMismatch,
    },
    /// A node sent a change other than a reset on an output that has no dataset yet.
    MissingReset {
        /// The output.
        output: OutputPort,
    },
    /// A node sent a change that doesn't fit its output's dataset.
    Edit {
        /// The output.
        output: OutputPort,
        /// Why the change doesn't fit.
        error: EditError,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node { node, error } => write!(f, "{node} failed: {error}"),
            Self::WrongOutputCount {
                node,
                expected,
                found,
            } => write!(
                f,
                "{node} returned {found} change lists for {expected} output ports"
            ),
            Self::OutputMismatch { output, mismatch } => {
                write!(
                    f,
                    "{output} doesn't match its declared schema: it {mismatch}"
                )
            }
            Self::MissingReset { output } => {
                write!(f, "{output} was changed before its first reset")
            }
            Self::Edit { output, error } => write!(f, "{output} can't take the change: {error}"),
        }
    }
}

impl core::error::Error for RunError {}

/// A node's input and output schemas, read when it was added, and its connections.
#[derive(Debug)]
struct Ports {
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    /// One entry per input port: the output port feeding it, if any.
    sources: Vec<Option<OutputPort>>,
    /// One entry per output port: the input ports it feeds, in the order they were connected.
    consumers: Vec<Vec<InputPort>>,
}

/// What a node has waiting for its next update.
#[derive(Debug)]
struct Inbox {
    /// One list per input port: the changes since the node last updated, oldest first.
    ///
    /// The nodes before this one fill it during a step, and this node empties it later in the
    /// same step, by updating or starting over. So it is empty between steps.
    changes: Vec<Vec<Change>>,
    /// The node is new or rewired, or [`Graph::wake`] asked for it.
    woken: bool,
    /// The node gets a reset on every input instead of `changes`. [`Node::update`] lists when.
    needs_reset: bool,
}

impl Inbox {
    fn new(inputs: usize) -> Self {
        Self {
            changes: vec![Vec::new(); inputs],
            woken: true,
            needs_reset: true,
        }
    }

    /// Whether the node should update in this step.
    fn is_due(&self) -> bool {
        self.woken || self.changes.iter().any(|changes| !changes.is_empty())
    }

    /// For a node whose input was just connected: it updates in the next step, with resets.
    fn rewired(&mut self) {
        self.woken = true;
        self.needs_reset = true;
    }

    /// Drops the queued changes and asks for resets instead, for a node that couldn't use
    /// them. The node isn't due again until new changes arrive or it is woken.
    fn wait_for_reset(&mut self) {
        for changes in &mut self.changes {
            changes.clear();
        }
        self.woken = false;
        self.needs_reset = true;
    }
}

/// What happened when the graph tried to update a node.
enum Update {
    /// An input is unconnected or has no data yet, so the node wasn't called.
    Waiting,
    /// The node ran and returned this.
    Ran(Result<Vec<Vec<Change>>, NodeError>),
}

/// The datasets feeding a node, one per input port in port order. `None` if a port is
/// unconnected or its source has no dataset yet.
fn input_datasets<'a>(
    ports: &Ports,
    outputs: &'a [Vec<Option<Dataset>>],
) -> Option<Vec<&'a Dataset>> {
    ports
        .sources
        .iter()
        .map(|source| {
            let from = (*source)?;
            outputs.get(from.node.0)?.get(from.port)?.as_ref()
        })
        .collect()
}

#[cfg(test)]
mod tests;
