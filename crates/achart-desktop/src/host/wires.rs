//! Choosing replacement ports without editing the graph (ADR 0067).

use achart_core::{Connection, Edge, Graph, InputPort, NodeId, Schema};

/// Alternatives for one wire, in preference order. Both ends use the replacement
/// schemas. The caller picks at most one and accounts for the original if none fit.
///
/// The graph still checks cycles, occupied inputs and feedback requirements. A
/// feedback wire needs the declared output schema; a forward wire uses the derived one.
pub(super) fn candidates(
    edge: Edge,
    (source, outputs): (NodeId, &[Schema]),
    ports: &[usize],
    (to, inputs): (InputPort, &[Schema]),
) -> Vec<Connection> {
    let Some(required) = inputs.get(to.port) else {
        return Vec::new();
    };
    ports
        .iter()
        .filter_map(|&port| {
            let produced = outputs.get(port)?;
            produced.satisfies(required).ok()?;
            Some(Connection {
                from: source.output(port),
                to,
                edge,
            })
        })
        .collect()
}

/// Makes `wire` over its kind of edge, and returns whether it fits. The callers leave view wires
/// out, since the app connects those. One that came here would stay a view wire.
pub(super) fn connect(graph: &mut Graph, wire: Connection) -> bool {
    let made = match wire.edge {
        Edge::Forward => graph.connect(wire.from, wire.to),
        Edge::Feedback => graph.connect_feedback(wire.from, wire.to),
        Edge::View => graph.connect_view(wire.from, wire.to),
    };
    made.is_ok()
}

/// The ports in `schemas` of the same kind as `old`, an output at `port`: the same key and
/// tags, which say what the port carries, whatever its columns. The port of the same number
/// comes first.
pub(super) fn same_kind(port: usize, old: &Schema, schemas: &[Schema]) -> Vec<usize> {
    let kind = |schema: &Schema| schema.key == old.key && schema.tags == old.tags;
    let same_number = schemas
        .get(port)
        .filter(|schema| kind(schema))
        .map(|_| port);
    let others = schemas
        .iter()
        .enumerate()
        .filter(|&(other, schema)| other != port && kind(schema))
        .map(|(other, _)| other);
    same_number.into_iter().chain(others).collect()
}
