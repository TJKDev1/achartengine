//! Which broker an order was meant for.

use std::collections::{BTreeMap, BTreeSet};

use achart_abi::tags::{LIVE_ORDERS, LIVE_ORDERS_BY_HAND, ORDERS, ORDERS_BY_HAND};
use achart_core::{Connection, Graph, NodeDescription, NodeId, Schema};

/// A broker as it was when the user asked for something: its settings, which name its account and
/// its market, and where its prices come from. After an edit the same node may trade something
/// else.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::host) struct Origin {
    pub(super) broker: NodeDescription,
    /// The nodes its other inputs than those for orders come from, all the way up.
    sources: BTreeMap<NodeId, NodeDescription>,
    /// The wires into those inputs and into those nodes.
    wires: Vec<Connection>,
}

impl Origin {
    /// `broker` as it is now, or `None` if it isn't in the graph.
    ///
    /// Its inputs for orders don't count, a strategy's and the user's. Any other may bring prices,
    /// also an optional one.
    pub(in crate::host) fn of(graph: &Graph, broker: NodeId) -> Option<Self> {
        let into = |node: NodeId| {
            let wires = graph.connections(node).into_iter();
            wires.filter(move |wire| wire.to.node == node)
        };
        let inputs = graph.inputs(broker)?;
        let brings_no_orders =
            |wire: &Connection| !inputs.get(wire.to.port).is_some_and(takes_orders);
        let mut wires: Vec<Connection> = into(broker).filter(brings_no_orders).collect();
        let mut to_follow = wires.clone();
        let mut sources = BTreeMap::new();
        // A feedback edge may lead back to the broker or to a node that was here before.
        let mut seen = BTreeSet::from([broker]);
        while let Some(wire) = to_follow.pop() {
            let node = wire.from.node;
            if seen.insert(node) {
                sources.insert(node, graph.description(node)?.clone());
                to_follow.extend(into(node));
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

/// Whether `input` is one for orders, by its tags.
fn takes_orders(input: &Schema) -> bool {
    let tags = [ORDERS, LIVE_ORDERS, ORDERS_BY_HAND, LIVE_ORDERS_BY_HAND];
    input.tags.iter().any(|tag| tags.contains(&tag.as_str()))
}
