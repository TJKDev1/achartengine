//! The graph's structure, apart from the nodes themselves: each node's ports and the
//! connections between them.
//!
//! These are free functions over the list of [`Ports`], apart from the graph's other per-node
//! lists, since they only read and change the connections.
//!
//! A connection is an edge of one of two kinds ([`Edge`]). A forward edge passes its source's
//! changes on in the same step, so its source runs first. A feedback edge passes them on at the
//! start of the next step, so its source runs after the node it feeds (ADR 0042). Both kinds
//! constrain the order the nodes run in, and a connection that would make that order a loop is
//! refused.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use super::{ConnectError, InputPort, Node, NodeId, OutputPort};
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::schema::Schema;

/// What a node told the graph when it was added, and its connections. Empty for a removed
/// node.
#[derive(Clone, Debug, Default)]
pub(super) struct Ports {
    pub(super) inputs: Vec<Schema>,
    pub(super) outputs: Vec<Schema>,
    /// See [`Node::journaled`].
    pub(super) journaled: bool,
    /// How to build the node again. `None` only for a removed node.
    pub(super) description: Option<NodeDescription>,
    /// One entry per input port: what feeds it, if anything.
    pub(super) sources: Vec<Option<Source>>,
    /// One entry per output port: the input ports it feeds, over either kind of edge, in the
    /// order they were connected.
    pub(super) consumers: Vec<Vec<InputPort>>,
    /// One entry per output port: a dataset with its schema's columns and no rows, which a
    /// feedback edge from it hands on until the port's first reset. `None` if the schema
    /// can't describe a dataset.
    pub(super) empty_outputs: Vec<Option<Dataset>>,
}

/// How an input gets its source's changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    /// In the same step: the source runs before the input's node.
    Forward,
    /// At the start of the next step: the source runs after the input's node (ADR 0042).
    Feedback,
}

/// What feeds an input port: an output port, over an edge of some kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) from: OutputPort,
    pub(super) edge: Edge,
}

/// A connection from `from` into `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Wire {
    pub(super) from: OutputPort,
    pub(super) to: InputPort,
    pub(super) edge: Edge,
}

impl Ports {
    /// The ports the node declared.
    pub(super) fn signature(&self) -> Signature {
        Signature {
            inputs: self.inputs.clone(),
            outputs: self.outputs.clone(),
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
            empty_outputs: outputs.iter().map(Dataset::empty).collect(),
            inputs,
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

/// Makes `wire`, after the checks [`Graph::connect`](super::Graph::connect) lists.
pub(super) fn connect(ports: &mut [Ports], wire: Wire) -> Result<(), ConnectError> {
    let Wire { from, to, edge } = wire;
    let produced = output_schema(ports, from).ok_or(ConnectError::NoSuchOutput { output: from })?;
    let (required, current) =
        input_slot(ports, to).ok_or(ConnectError::NoSuchInput { input: to })?;
    if current.is_some() {
        return Err(ConnectError::InputTaken { input: to });
    }
    produced
        .satisfies(required)
        .map_err(|mismatch| ConnectError::Mismatch { from, to, mismatch })?;
    // If `then` already runs before `first`, directly or through others, the order would be a
    // loop. A feedback edge from a node into itself is one too.
    let (first, then) = run_order(edge, from.node, to.node);
    if reaches(ports, then, first) {
        return Err(ConnectError::Cycle { from, to });
    }
    if let Some(slot) = ports
        .get_mut(to.node.0)
        .and_then(|ports| ports.sources.get_mut(to.port))
    {
        *slot = Some(Source { from, edge });
    }
    if let Some(consumers) = ports
        .get_mut(from.node.0)
        .and_then(|ports| ports.consumers.get_mut(from.port))
    {
        consumers.push(to);
    }
    Ok(())
}

/// Removes the connection into `port`, and returns what fed it. `None` if the port doesn't
/// exist or wasn't connected.
pub(super) fn disconnect(ports: &mut [Ports], port: InputPort) -> Option<Source> {
    let source = ports
        .get_mut(port.node.0)?
        .sources
        .get_mut(port.port)?
        .take()?;
    if let Some(consumers) = ports
        .get_mut(source.from.node.0)
        .and_then(|ports| ports.consumers.get_mut(source.from.port))
    {
        consumers.retain(|&consumer| consumer != port);
    }
    Some(source)
}

/// Removes every connection into and out of `node`, and returns them: the ones into it by
/// input port, then the ones out of it by output port, each in the order they were made.
pub(super) fn disconnect_all(ports: &mut [Ports], node: NodeId) -> Vec<Wire> {
    let wires = wires_of(ports, node);
    for wire in &wires {
        disconnect(ports, wire.to);
    }
    wires
}

/// The connections into and out of `node`, as [`disconnect_all`] lists them.
fn wires_of(ports: &[Ports], node: NodeId) -> Vec<Wire> {
    let Some(own) = ports.get(node.0) else {
        return Vec::new();
    };
    let into = own.sources.iter().enumerate().filter_map(|(port, source)| {
        let Source { from, edge } = (*source)?;
        Some(Wire {
            from,
            to: node.input(port),
            edge,
        })
    });
    let out_of = own.consumers.iter().enumerate().flat_map(|(port, inputs)| {
        inputs.iter().filter_map(move |&to| {
            let edge = input_slot(ports, to)?.1?.edge;
            Some(Wire {
                from: node.output(port),
                to,
                edge,
            })
        })
    });
    into.chain(out_of).collect()
}

/// Whether `wire` is made.
pub(super) fn is_wired(ports: &[Ports], wire: Wire) -> bool {
    let source = Source {
        from: wire.from,
        edge: wire.edge,
    };
    input_slot(ports, wire.to).is_some_and(|(_, current)| current == Some(source))
}

/// The kind of edge into `port`, or `None` if nothing feeds it.
pub(super) fn edge_into(ports: &[Ports], port: InputPort) -> Option<Edge> {
    Some(input_slot(ports, port)?.1?.edge)
}

pub(super) fn output_schema(ports: &[Ports], port: OutputPort) -> Option<&Schema> {
    ports.get(port.node.0)?.outputs.get(port.port)
}

/// The schema input `port` needs, and what feeds it now.
pub(super) fn input_slot(ports: &[Ports], port: InputPort) -> Option<(&Schema, Option<Source>)> {
    let own = ports.get(port.node.0)?;
    Some((own.inputs.get(port.port)?, *own.sources.get(port.port)?))
}

/// For each node, the nodes that must run after it, once per connection: the nodes its forward
/// edges feed, and the sources of the feedback edges into it.
pub(super) fn must_run_after(ports: &[Ports]) -> Vec<Vec<NodeId>> {
    let mut after = vec![Vec::new(); ports.len()];
    for (node, own) in ports.iter().enumerate() {
        for source in own.sources.iter().flatten() {
            let (first, then) = run_order(source.edge, source.from.node, NodeId(node));
            if let Some(list) = after.get_mut(first.0) {
                list.push(then);
            }
        }
    }
    after
}

/// The node an edge of kind `edge` from `from` into `to` runs first, and the one it runs
/// second.
fn run_order(edge: Edge, from: NodeId, to: NodeId) -> (NodeId, NodeId) {
    match edge {
        Edge::Forward => (from, to),
        Edge::Feedback => (to, from),
    }
}

/// Whether `target` is `start` or must run after it.
fn reaches(ports: &[Ports], start: NodeId, target: NodeId) -> bool {
    let after = must_run_after(ports);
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
            stack.extend(after.get(node.0).into_iter().flatten());
        }
    }
    false
}
