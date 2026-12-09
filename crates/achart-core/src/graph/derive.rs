//! Output schemas derived from the schemas feeding a node's inputs (#70, ADR 0032).
//!
//! A node's output schemas are a function of what feeds its inputs now, never of earlier
//! wiring, so a replay or an undo that makes the same connections gets the same schemas. The
//! graph derives them again after every edit that rewires a node, and drops the connections
//! out of it that no longer fit.

use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::mem;

use super::{Graph, InputPort, NodeId, OutputPort, wiring};
use crate::schema::Schema;

impl Graph {
    /// What output port `port` produces now: what its node's [`Node::outputs_for`] gives for
    /// the schemas feeding its inputs, or what [`Node::outputs`] gives while an input is
    /// unconnected. `None` if the port doesn't exist.
    ///
    /// [`Node::outputs_for`]: super::Node::outputs_for
    /// [`Node::outputs`]: super::Node::outputs
    #[must_use]
    pub fn output_schema(&self, port: OutputPort) -> Option<&Schema> {
        wiring::output_schema(&self.ports, port)
    }

    /// Hands over the connections the graph dropped because they no longer fit, oldest first,
    /// and forgets them.
    ///
    /// An edit that changes what feeds a node can change the node's output schemas
    /// ([`Node::outputs_for`]), and with them the schemas of the nodes it feeds. A connection
    /// out of a changed output that the output no longer satisfies is dropped, and its input
    /// waits as after [`disconnect`](Self::disconnect). A [`replace`](Self::replace) also drops
    /// the connections that don't fit the new node. Connections a [`remove`](Self::remove)
    /// takes with the node aren't listed.
    ///
    /// The host calls this after its edits to tell the user which connections went. An
    /// [undo](Self::undo) of the edit connects them again.
    ///
    /// [`Node::outputs_for`]: super::Node::outputs_for
    pub fn take_dropped(&mut self) -> Vec<(OutputPort, InputPort)> {
        mem::take(&mut self.dropped)
    }

    /// Derives the output schemas of `starts`, and of every node downstream of a schema that
    /// changed, in [`order`](Self::order). A connection out of a changed output that no longer
    /// fits is dropped. Returns the dropped connections, in the order they were dropped, and
    /// adds them to [`take_dropped`](Self::take_dropped)'s list.
    ///
    /// The order puts a node after everything feeding it, so each node is derived once, from
    /// its sources' final schemas. Dropping a connection only removes an edge, so the order
    /// computed at the start stays valid.
    pub(super) fn rederive(
        &mut self,
        starts: impl IntoIterator<Item = NodeId>,
    ) -> Vec<(OutputPort, InputPort)> {
        let mut pending: BTreeSet<NodeId> = starts.into_iter().collect();
        let mut dropped = Vec::new();
        for node in self.order() {
            if !pending.remove(&node) {
                continue;
            }
            let derived = self.derived_outputs(node);
            let Some(ports) = self.ports.get_mut(node.0) else {
                continue;
            };
            if ports.outputs == derived {
                continue;
            }
            ports.outputs = derived;
            let wires: Vec<(OutputPort, InputPort)> = ports
                .consumers
                .iter()
                .enumerate()
                .flat_map(|(port, inputs)| inputs.iter().map(move |&to| (node.output(port), to)))
                .collect();
            for (from, to) in wires {
                pending.insert(to.node);
                if !self.fits(from, to) {
                    wiring::disconnect(&mut self.ports, to);
                    dropped.push((from, to));
                }
            }
        }
        self.dropped.extend(dropped.iter().copied());
        dropped
    }

    /// The output schemas `node` has with what feeds its inputs now. Its declared ones while an
    /// input is unconnected, or when what it derives doesn't satisfy them.
    fn derived_outputs(&self, node: NodeId) -> Vec<Schema> {
        let (Some(ports), Some(built)) = (
            self.ports.get(node.0),
            self.nodes.get(node.0).and_then(Option::as_ref),
        ) else {
            return Vec::new();
        };
        let declared = &ports.declared_outputs;
        wiring::input_schemas(&self.ports, node)
            .and_then(|inputs| within(built.outputs_for(&inputs), declared))
            .unwrap_or_else(|| declared.clone())
    }

    /// Whether `from`'s schema satisfies what `to` needs.
    fn fits(&self, from: OutputPort, to: InputPort) -> bool {
        let produced = wiring::output_schema(&self.ports, from);
        let required = wiring::input_slot(&self.ports, to).map(|(schema, _)| schema);
        match (produced, required) {
            (Some(produced), Some(required)) => produced.satisfies(required).is_ok(),
            (None, _) | (_, None) => false,
        }
    }
}

/// `derived` with each port's tags taken from `declared`, if it has a schema for each declared
/// port and each satisfies the declared one. `None` otherwise.
///
/// The tags come from the declared ports because the host grants them (ADR 0031): a node that
/// passes its input through mustn't pass on a tag such as `orders` it wasn't granted.
fn within(derived: Vec<Schema>, declared: &[Schema]) -> Option<Vec<Schema>> {
    if derived.len() != declared.len() {
        return None;
    }
    derived
        .into_iter()
        .zip(declared)
        .map(|(schema, declared)| {
            let schema = Schema {
                tags: declared.tags.clone(),
                ..schema
            };
            schema.satisfies(declared).is_ok().then_some(schema)
        })
        .collect()
}
