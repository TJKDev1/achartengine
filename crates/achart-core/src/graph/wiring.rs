//! The graph's structure, apart from the nodes themselves: each node's ports and the
//! connections between them.
//!
//! These are free functions over the list of [`Ports`], apart from the graph's other per-node
//! lists, since they only read and change the connections.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use super::{ConnectError, InputPort, Node, NodeId, OutputPort};
use crate::description::NodeDescription;
use crate::schema::Schema;

/// What a node told the graph when it was added, and its connections. Empty for a removed
/// node.
#[derive(Clone, Debug, Default)]
pub(super) struct Ports {
    pub(super) inputs: Vec<Schema>,
    /// What each output produces now: what [`Node::outputs_for`] gives for the schemas feeding
    /// the inputs, or `declared_outputs` while an input is unconnected.
    pub(super) outputs: Vec<Schema>,
    /// The least each output promises whatever feeds the inputs, from [`Node::outputs`].
    /// `outputs` is derived within these.
    pub(super) declared_outputs: Vec<Schema>,
    /// See [`Node::journaled`].
    pub(super) journaled: bool,
    /// How to build the node again. `None` only for a removed node.
    pub(super) description: Option<NodeDescription>,
    /// One entry per input port: the output port feeding it, if any.
    pub(super) sources: Vec<Option<OutputPort>>,
    /// One entry per output port: the input ports it feeds, in the order they were connected.
    pub(super) consumers: Vec<Vec<InputPort>>,
}

impl Ports {
    /// The ports the node declared.
    pub(super) fn signature(&self) -> Signature {
        Signature {
            inputs: self.inputs.clone(),
            outputs: self.declared_outputs.clone(),
            journaled: self.journaled,
        }
    }
}

/// The ports a node declared when it was added: what it reads, what it produces, and whether
/// it is journaled. The history keeps it for each node an undo builds again, and the rebuilt
/// node has to declare the same, or the connections the undo makes might not fit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Signature {
    inputs: Vec<Schema>,
    outputs: Vec<Schema>,
    journaled: bool,
}

/// A node built from its description, with the ports it declared, before it goes in a slot.
///
/// The ports are read when it is built, so an undo can check them before making any edit, and
/// the node is asked for them only once.
#[derive(Debug)]
pub(super) struct Built {
    pub(super) node: Box<dyn Node>,
    pub(super) description: NodeDescription,
    /// The node's ports, unconnected. Their description is `None` until it goes in a slot.
    ports: Ports,
}

impl Built {
    pub(super) fn new(node: Box<dyn Node>, description: NodeDescription) -> Self {
        let inputs = node.inputs();
        let outputs = node.outputs();
        let ports = Ports {
            sources: vec![None; inputs.len()],
            consumers: vec![Vec::new(); outputs.len()],
            inputs,
            declared_outputs: outputs.clone(),
            outputs,
            journaled: node.journaled(),
            description: None,
        };
        Self {
            node,
            description,
            ports,
        }
    }

    /// Whether the node declared `signature`.
    pub(super) fn has(&self, signature: &Signature) -> bool {
        self.ports.signature() == *signature
    }

    /// The node and the ports it has in its slot.
    pub(super) fn into_slot(self) -> (Box<dyn Node>, Ports) {
        let ports = Ports {
            description: Some(self.description),
            ..self.ports
        };
        (self.node, ports)
    }
}

/// Feeds `from` into `to`, after the checks [`Graph::connect`](super::Graph::connect) lists.
pub(super) fn connect(
    ports: &mut [Ports],
    from: OutputPort,
    to: InputPort,
) -> Result<(), ConnectError> {
    let produced = output_schema(ports, from).ok_or(ConnectError::NoSuchOutput { output: from })?;
    let (required, current) =
        input_slot(ports, to).ok_or(ConnectError::NoSuchInput { input: to })?;
    if current.is_some() {
        return Err(ConnectError::InputTaken { input: to });
    }
    produced
        .satisfies(required)
        .map_err(|mismatch| ConnectError::Mismatch { from, to, mismatch })?;
    // If `to`'s node already feeds `from`'s node, this connection would close a loop.
    if reaches(ports, to.node, from.node) {
        return Err(ConnectError::Cycle { from, to });
    }
    if let Some(slot) = ports
        .get_mut(to.node.0)
        .and_then(|ports| ports.sources.get_mut(to.port))
    {
        *slot = Some(from);
    }
    if let Some(consumers) = ports
        .get_mut(from.node.0)
        .and_then(|ports| ports.consumers.get_mut(from.port))
    {
        consumers.push(to);
    }
    Ok(())
}

/// Removes the connection into `port`, and returns the output port that fed it. `None` if
/// the port doesn't exist or wasn't connected.
pub(super) fn disconnect(ports: &mut [Ports], port: InputPort) -> Option<OutputPort> {
    let from = ports
        .get_mut(port.node.0)?
        .sources
        .get_mut(port.port)?
        .take()?;
    if let Some(consumers) = ports
        .get_mut(from.node.0)
        .and_then(|ports| ports.consumers.get_mut(from.port))
    {
        consumers.retain(|&consumer| consumer != port);
    }
    Some(from)
}

/// Removes every connection into and out of `node`, and returns them: the ones into it by
/// input port, then the ones out of it by output port, each in the order they were made.
pub(super) fn disconnect_all(ports: &mut [Ports], node: NodeId) -> Vec<(OutputPort, InputPort)> {
    let Some(own) = ports.get(node.0) else {
        return Vec::new();
    };
    let into = own
        .sources
        .iter()
        .enumerate()
        .filter_map(|(port, from)| Some(((*from)?, node.input(port))));
    let out_of = own
        .consumers
        .iter()
        .enumerate()
        .flat_map(|(port, inputs)| inputs.iter().map(move |&to| (node.output(port), to)));
    let wires: Vec<(OutputPort, InputPort)> = into.chain(out_of).collect();
    for &(_, to) in &wires {
        disconnect(ports, to);
    }
    wires
}

/// Whether `from` feeds `to`.
pub(super) fn is_wired(ports: &[Ports], from: OutputPort, to: InputPort) -> bool {
    input_slot(ports, to).is_some_and(|(_, source)| source == Some(from))
}

pub(super) fn output_schema(ports: &[Ports], port: OutputPort) -> Option<&Schema> {
    ports.get(port.node.0)?.outputs.get(port.port)
}

/// Every connection out of `node`, by output port, then in the order the consumers connected.
pub(super) fn consumer_wires(ports: &[Ports], node: NodeId) -> Vec<(OutputPort, InputPort)> {
    ports.get(node.0).map_or_else(Vec::new, |ports| {
        ports
            .consumers
            .iter()
            .enumerate()
            .flat_map(|(port, inputs)| inputs.iter().map(move |&to| (node.output(port), to)))
            .collect()
    })
}

/// The schema of the output feeding each of `node`'s inputs, in port order. `None` if there is
/// no such node or an input is unconnected.
pub(super) fn input_schemas(ports: &[Ports], node: NodeId) -> Option<Vec<Schema>> {
    ports
        .get(node.0)?
        .sources
        .iter()
        .map(|source| output_schema(ports, (*source)?).cloned())
        .collect()
}

/// The schema input `port` needs, and what feeds it now.
pub(super) fn input_slot(
    ports: &[Ports],
    port: InputPort,
) -> Option<(&Schema, Option<OutputPort>)> {
    let own = ports.get(port.node.0)?;
    Some((own.inputs.get(port.port)?, *own.sources.get(port.port)?))
}

/// For each node, the nodes its outputs feed, once per connection.
pub(super) fn downstream(ports: &[Ports]) -> Vec<Vec<NodeId>> {
    ports
        .iter()
        .map(|own| {
            own.consumers
                .iter()
                .flatten()
                .map(|input| input.node)
                .collect()
        })
        .collect()
}

/// Whether `target` is `start` or downstream of it.
fn reaches(ports: &[Ports], start: NodeId, target: NodeId) -> bool {
    let downstream = downstream(ports);
    let mut visited = vec![false; ports.len()];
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
