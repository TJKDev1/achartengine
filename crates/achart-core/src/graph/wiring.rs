//! The graph's structure, apart from the nodes themselves: each node's ports and the
//! connections between them.
//!
//! These are free functions over the list of [`Ports`], apart from the graph's other per-node
//! lists, since they only read and change the connections.
//!
//! A connection is an edge of one of three kinds ([`Edge`]). A forward edge passes its source's
//! changes on in the same step, so its source runs first. A feedback edge passes them on at the
//! start of the next step, so its source runs after the node it feeds (ADR 0042). Both kinds
//! constrain the order the nodes run in, and a connection that would make that order a loop is
//! refused.
//!
//! A view wire runs as a forward edge does, and gives way to the other two, the user's wires. It
//! only goes into a node that nothing has to run after: one without outputs and without a feedback
//! edge into it. So no loop goes through a view wire, and none keeps a wire of the user's out.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use super::{ConnectError, InputPort, Node, NodeId, OutputPort};
use crate::column::ColumnType;
use crate::dataset::Dataset;
use crate::description::NodeDescription;
use crate::schema::Schema;

/// What a node told the graph when it was added, and its connections. Empty for a removed
/// node.
#[derive(Clone, Debug, Default)]
pub(super) struct Ports {
    pub(super) inputs: Vec<Schema>,
    /// What each output produces now: what [`Node::outputs_for`] gives for the schemas feeding
    /// the inputs, or `declared_outputs` while a required input is unconnected.
    pub(super) outputs: Vec<Schema>,
    /// The least each output promises whatever feeds the inputs, from [`Node::outputs`].
    /// `outputs` is derived within these.
    pub(super) declared_outputs: Vec<Schema>,
    /// See [`Node::journaled`].
    pub(super) journaled: bool,
    /// See [`Node::live_window`].
    pub(super) live_window: u64,
    /// How to build the node again. `None` only for a removed node.
    pub(super) description: Option<NodeDescription>,
    /// One entry per input port: for an optional one, a dataset with its schema's columns and no
    /// rows, which it reads while nothing feeds it. `None` for a required input, and for one
    /// whose schema can't describe a dataset. See [`Node::input_is_optional`].
    pub(super) empty_inputs: Vec<Option<Dataset>>,
    /// One entry per input port: what feeds it, if anything.
    pub(super) sources: Vec<Option<Source>>,
    /// One entry per output port: the input ports it feeds, over any kind of edge, in the
    /// order they were connected.
    pub(super) consumers: Vec<Vec<InputPort>>,
    /// One entry per output port: a dataset with its schema's columns and no rows, which a
    /// feedback edge from it hands on until the port's first reset. `None` if the schema
    /// can't describe a dataset.
    pub(super) empty_outputs: Vec<Option<Dataset>>,
}

/// The kind of a connection: how its input gets the changes of the output feeding it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Edge {
    /// In the same step: the output's node runs before the input's
    /// ([`Graph::connect`](super::Graph::connect)).
    #[default]
    Forward,
    /// At the start of the next step: the output's node runs after the input's
    /// ([`Graph::connect_feedback`](super::Graph::connect_feedback), ADR 0042).
    Feedback,
    /// In the same step, as over a forward edge, but the connection isn't the user's: it says what
    /// a panel shows now ([`Graph::connect_view`](super::Graph::connect_view)). It is in no undo
    /// step and isn't saved, and it gives way to the other two kinds.
    View,
}

impl Edge {
    /// Whether the connection is one of the user's wiring: saved, and taken back by an undo. A view
    /// wire is neither.
    #[must_use]
    pub const fn is_users(self) -> bool {
        match self {
            Self::Forward | Self::Feedback => true,
            Self::View => false,
        }
    }
}

/// A connection from an output port to an input port, over an edge of some kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Connection {
    /// The output port.
    pub from: OutputPort,
    /// The input port.
    pub to: InputPort,
    /// How `to` gets `from`'s changes.
    pub edge: Edge,
}

/// What feeds an input port: an output port, over an edge of some kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) from: OutputPort,
    pub(super) edge: Edge,
}

impl Connection {
    /// A connection over a forward edge, as [`Graph::connect`](super::Graph::connect) makes.
    #[must_use]
    pub const fn forward(from: OutputPort, to: InputPort) -> Self {
        Self {
            from,
            to,
            edge: Edge::Forward,
        }
    }

    /// A connection over a feedback edge, as
    /// [`Graph::connect_feedback`](super::Graph::connect_feedback) makes.
    #[must_use]
    pub const fn feedback(from: OutputPort, to: InputPort) -> Self {
        Self {
            from,
            to,
            edge: Edge::Feedback,
        }
    }

    /// A view wire, as [`Graph::connect_view`](super::Graph::connect_view) makes.
    #[must_use]
    pub const fn view(from: OutputPort, to: InputPort) -> Self {
        Self {
            from,
            to,
            edge: Edge::View,
        }
    }

    /// [`Edge::is_users`] of its edge.
    pub(super) fn is_users(&self) -> bool {
        self.edge.is_users()
    }

    /// What feeds `to` over this connection.
    pub(super) fn source(self) -> Source {
        Source {
            from: self.from,
            edge: self.edge,
        }
    }
}

impl Ports {
    /// The ports the node declared.
    pub(super) fn signature(&self) -> Signature {
        Signature {
            inputs: self.inputs.clone(),
            optional: self.empty_inputs.iter().map(Option::is_some).collect(),
            outputs: self.declared_outputs.clone(),
            journaled: self.journaled,
            live_window: self.live_window,
        }
    }
}

/// The ports a node declared when it was added: what it reads, what it produces, whether it is
/// journaled, and its live window. The history keeps it for each node an undo builds again, and
/// the rebuilt node has to declare the same, or the connections the undo makes might not fit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Signature {
    inputs: Vec<Schema>,
    /// One flag per input port: whether it is optional.
    optional: Vec<bool>,
    outputs: Vec<Schema>,
    journaled: bool,
    live_window: u64,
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
    pub(super) ports: Ports,
}

impl Built {
    pub(super) fn new(node: Box<dyn Node>, description: NodeDescription) -> Self {
        let inputs = node.inputs();
        let outputs = node.outputs();
        let mut empty_outputs = Vec::with_capacity(outputs.len());
        for schema in &outputs {
            empty_outputs.push(Dataset::empty(schema));
        }
        let mut empty_inputs = Vec::with_capacity(inputs.len());
        for (port, schema) in inputs.iter().enumerate() {
            let optional = node.input_is_optional(port);
            empty_inputs.push(if optional {
                Dataset::empty(schema)
            } else {
                None
            });
        }
        let ports = Ports {
            empty_inputs,
            sources: vec![None; inputs.len()],
            consumers: vec![Vec::new(); outputs.len()],
            empty_outputs,
            inputs,
            declared_outputs: outputs.clone(),
            outputs,
            journaled: node.journaled(),
            live_window: node.live_window(),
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

/// Makes `connection`, after [`check`] and once nothing feeds its input any more.
pub(super) fn connect(ports: &mut [Ports], connection: Connection) {
    let Connection { from, to, .. } = connection;
    if let Some(slot) = ports
        .get_mut(to.node.0)
        .and_then(|ports| ports.sources.get_mut(to.port))
    {
        *slot = Some(connection.source());
    }
    if let Some(consumers) = ports
        .get_mut(from.node.0)
        .and_then(|ports| ports.consumers.get_mut(from.port))
    {
        consumers.push(to);
    }
}

/// Whether view wires may go into `node`: it has no outputs, and no feedback edge feeds it.
fn takes_view_wires(ports: &[Ports], node: NodeId) -> bool {
    ports.get(node.0).is_some_and(|own| {
        let mut sources = own.sources.iter().flatten();
        own.declared_outputs.is_empty() && !sources.any(|source| source.edge == Edge::Feedback)
    })
}

/// The first input of `node` that isn't optional. The node waits while that one has no rows.
fn required_input(ports: &[Ports], node: NodeId) -> Option<InputPort> {
    let own = ports.get(node.0)?;
    let port = own.empty_inputs.iter().position(Option::is_none)?;
    Some(node.input(port))
}

/// What the output of `connection` hands on and what its input needs, if both exist and the user
/// hasn't connected the input.
fn ends(ports: &[Ports], connection: Connection) -> Result<(&Schema, &Schema), ConnectError> {
    let Connection { from, to, .. } = connection;
    let produced = fed_schema(ports, connection.source())
        .ok_or(ConnectError::NoSuchOutput { output: from })?;
    let (required, current) =
        input_slot(ports, to).ok_or(ConnectError::NoSuchInput { input: to })?;
    if current.is_some_and(|source| source.edge.is_users()) {
        return Err(ConnectError::InputTaken { input: to });
    }
    Ok((produced, required))
}

/// What a view wire needs besides [`check`], in the order that
/// [`Graph::connect_view`](super::Graph::connect_view) lists.
pub(super) fn check_view(ports: &[Ports], connection: Connection) -> Result<(), ConnectError> {
    ends(ports, connection)?;
    let to = connection.to;
    if !takes_view_wires(ports, to.node) {
        return Err(ConnectError::NotForViews { input: to });
    }
    match required_input(ports, to.node) {
        Some(input) => Err(ConnectError::ViewIntoRequired { input }),
        None => Ok(()),
    }
}

/// Whether `connection` can be made: the checks that [`Graph::connect`](super::Graph::connect)
/// lists. A view wire needs [`check_view`] too.
pub(super) fn check(ports: &[Ports], connection: Connection) -> Result<(), ConnectError> {
    let Connection { from, to, edge } = connection;
    let (produced, required) = ends(ports, connection)?;
    produced
        .satisfies(required)
        .map_err(|mismatch| ConnectError::Mismatch { from, to, mismatch })?;
    // A loop in the run order: `later` already runs before `earlier`, directly or through
    // others. A feedback edge from a node into itself is one too.
    let (earlier, later) = run_order(edge, from.node, to.node);
    if reaches(ports, later, earlier) {
        return Err(ConnectError::Cycle { from, to });
    }
    // The graph dates rows fed back by their time to tell history from new rows, so any other
    // key could pass history round the loop (ADR 0047).
    if edge == Edge::Feedback && produced.key != Some(ColumnType::Timestamp) {
        return Err(ConnectError::NotKeyedByTime { from });
    }
    if edge == Edge::Feedback && empty_output(ports, from).is_none() {
        return Err(ConnectError::NoEmptyDataset { from });
    }
    Ok(())
}

/// Removes the connection into `port`, and returns it. `None` if the port doesn't exist or
/// wasn't connected.
pub(super) fn disconnect(ports: &mut [Ports], port: InputPort) -> Option<Connection> {
    let Source { from, edge } = ports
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
    Some(Connection {
        from,
        to: port,
        edge,
    })
}

/// Removes every connection into and out of `node`, and returns them: the ones into it by
/// input port, then the ones out of it by output port, each in the order they were made.
pub(super) fn disconnect_all(ports: &mut [Ports], node: NodeId) -> Vec<Connection> {
    let connections = connections_of(ports, node);
    for connection in &connections {
        disconnect(ports, connection.to);
    }
    connections
}

/// The connections into and out of `node`, as [`disconnect_all`] lists them.
pub(super) fn connections_of(ports: &[Ports], node: NodeId) -> Vec<Connection> {
    let mut connections = wires_into(ports, node);
    connections.extend(consumer_connections(ports, node));
    connections
}

/// The connections into `node`, by input port.
fn wires_into(ports: &[Ports], node: NodeId) -> Vec<Connection> {
    let mut connections = Vec::new();
    for port in 0..input_count(ports, node) {
        if let Some(connection) = connection_into(ports, node.input(port)) {
            connections.push(connection);
        }
    }
    connections
}

/// How many input ports `node` has.
pub(super) fn input_count(ports: &[Ports], node: NodeId) -> usize {
    ports.get(node.0).map_or(0, |own| own.sources.len())
}

/// The connection into `port`, or `None` if nothing feeds it.
pub(super) fn connection_into(ports: &[Ports], port: InputPort) -> Option<Connection> {
    let (_, source) = input_slot(ports, port)?;
    let Source { from, edge } = source?;
    Some(Connection {
        from,
        to: port,
        edge,
    })
}

/// Whether `connection` is made.
pub(super) fn is_wired(ports: &[Ports], connection: Connection) -> bool {
    connection_into(ports, connection.to) == Some(connection)
}

pub(super) fn output_schema(ports: &[Ports], port: OutputPort) -> Option<&Schema> {
    ports.get(port.node.0)?.outputs.get(port.port)
}

/// The schema `source` hands its input: the output's derived schema over a forward edge or a view
/// wire, and its declared one over a feedback edge.
///
/// A feedback edge goes against the order schemas are derived in, so its target can't wait
/// for its source's derived schema. Taking the declared one keeps derivation a single pass
/// that never loops: what flows back over the edge never changes what the target derives.
pub(super) fn fed_schema(ports: &[Ports], source: Source) -> Option<&Schema> {
    let own = ports.get(source.from.node.0)?;
    match source.edge {
        Edge::Forward | Edge::View => own.outputs.get(source.from.port),
        Edge::Feedback => own.declared_outputs.get(source.from.port),
    }
}

/// The empty dataset a feedback edge from `port` hands on until the port's first reset, or
/// `None` if its declared schema can't describe one.
pub(super) fn empty_output(ports: &[Ports], port: OutputPort) -> Option<&Dataset> {
    ports
        .get(port.node.0)?
        .empty_outputs
        .get(port.port)?
        .as_ref()
}

/// The empty dataset optional input `port` reads while nothing feeds it, or `None` for a
/// required input.
pub(super) fn empty_input(ports: &[Ports], port: InputPort) -> Option<&Dataset> {
    ports
        .get(port.node.0)?
        .empty_inputs
        .get(port.port)?
        .as_ref()
}

/// Every connection out of `node`, by output port, then in the order the consumers connected.
pub(super) fn consumer_connections(ports: &[Ports], node: NodeId) -> Vec<Connection> {
    let Some(own) = ports.get(node.0) else {
        return Vec::new();
    };
    let mut connections = Vec::new();
    for consumers in &own.consumers {
        for &to in consumers {
            if let Some(connection) = connection_into(ports, to) {
                connections.push(connection);
            }
        }
    }
    connections
}

/// The schema fed to each of `node`'s inputs, in port order, as [`fed_schema`] gives it, or the
/// declared one of an optional input that is unconnected. `None` if there is no such node or a
/// required input is unconnected.
pub(super) fn input_schemas(ports: &[Ports], node: NodeId) -> Option<Vec<Schema>> {
    let own = ports.get(node.0)?;
    let mut schemas = Vec::with_capacity(own.sources.len());
    for (port, source) in own.sources.iter().enumerate() {
        let schema = if let Some(source) = *source {
            fed_schema(ports, source)?
        } else {
            empty_input(ports, node.input(port))?;
            own.inputs.get(port)?
        };
        schemas.push(schema.clone());
    }
    Some(schemas)
}

/// The schema input `port` needs, and what feeds it now.
pub(super) fn input_slot(ports: &[Ports], port: InputPort) -> Option<(&Schema, Option<Source>)> {
    let own = ports.get(port.node.0)?;
    Some((own.inputs.get(port.port)?, *own.sources.get(port.port)?))
}

/// For each node, the nodes that must run after it, once per connection: the nodes its forward
/// edges and view wires feed, and the sources of the feedback edges into it.
pub(super) fn must_run_after(ports: &[Ports]) -> Vec<Vec<NodeId>> {
    run_after(ports, |_| true)
}

/// [`must_run_after`], by the connections of the kinds that `counts` picks.
fn run_after(ports: &[Ports], counts: fn(Edge) -> bool) -> Vec<Vec<NodeId>> {
    let mut after = vec![Vec::new(); ports.len()];
    for (node, own) in ports.iter().enumerate() {
        for source in own.sources.iter().flatten() {
            if !counts(source.edge) {
                continue;
            }
            let (earlier, later) = run_order(source.edge, source.from.node, NodeId(node));
            if let Some(list) = after.get_mut(earlier.0) {
                list.push(later);
            }
        }
    }
    after
}

/// The node an edge of kind `edge` from `from` into `to` runs first, and the one it runs
/// after it.
fn run_order(edge: Edge, from: NodeId, to: NodeId) -> (NodeId, NodeId) {
    match edge {
        Edge::Forward | Edge::View => (from, to),
        Edge::Feedback => (to, from),
    }
}

/// Whether `target` is `start` or must run after it, by the user's wires.
///
/// View wires don't count. They give way to a feedback edge into their node, and nothing else has
/// to run after that node, so a loop through one never comes about.
fn reaches(ports: &[Ports], start: NodeId, target: NodeId) -> bool {
    let after = run_after(ports, Edge::is_users);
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
