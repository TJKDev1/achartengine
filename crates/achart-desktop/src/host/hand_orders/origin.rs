//! Which broker an order was meant for.

use std::collections::BTreeMap;

use achart_core::{Connection, Graph, NodeDescription, NodeId};

/// A broker as it was when the user asked for something: its settings, which name its account and
/// its market, and where its prices come from. After an edit the same node may trade something
/// else.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Origin {
    pub(super) broker: NodeDescription,
    /// The nodes its required inputs come from, all the way up.
    sources: BTreeMap<NodeId, NodeDescription>,
    /// The wires into those inputs and into those nodes.
    wires: Vec<Connection>,
}

impl Origin {
    /// `broker` as it is now, or `None` if it isn't in the graph.
    ///
    /// Its optional inputs don't count: they bring the orders, of a strategy and of the user.
    pub(super) fn of(graph: &Graph, broker: NodeId) -> Option<Self> {
        let into = |node: NodeId| {
            let wires = graph.connections(node).into_iter();
            wires.filter(move |wire| wire.to.node == node)
        };
        let is_required = |wire: &Connection| graph.input_is_optional(wire.to) == Some(false);
        let mut wires: Vec<Connection> = into(broker).filter(is_required).collect();
        let mut sources = BTreeMap::new();
        let mut next = 0;
        while let Some(wire) = wires.get(next) {
            let node = wire.from.node;
            next += 1;
            // A feedback edge may lead back to the broker or to a node that was here before.
            if node != broker && !sources.contains_key(&node) {
                sources.insert(node, graph.description(node)?.clone());
                wires.extend(into(node));
            }
        }
        Some(Self {
            broker: graph.description(broker)?.clone(),
            sources,
            wires,
        })
    }
}
