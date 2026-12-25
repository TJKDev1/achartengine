//! Output schemas derived from the schemas feeding a node's inputs (#70, ADR 0032).
//!
//! A node's output schemas are a function of what feeds its inputs now, never of earlier
//! wiring, so a replay or an undo that makes the same connections gets the same schemas. The
//! graph derives them again after every edit that rewires a node, and drops the connections
//! out of it that no longer fit.

use alloc::vec;
use alloc::vec::Vec;
use core::mem;

use super::wiring::{Connection, Edge};
use super::{Graph, NodeId, OutputPort, wiring};
use crate::schema::Schema;

impl Graph {
    /// What output port `port` produces now: what its node's [`Node::outputs_for`] gives for
    /// the schemas feeding its inputs, or what [`Node::outputs`] gives while a required input
    /// is unconnected. `None` if the port doesn't exist.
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
    /// out of a changed output that the output no longer satisfies is dropped, and the node it
    /// fed goes on as after [`disconnect`](Self::disconnect). A [`replace`](Self::replace) also drops
    /// the connections that don't fit the new node. Connections a [`remove`](Self::remove)
    /// takes with the node aren't listed, and neither are view wires
    /// ([`connect_view`](Self::connect_view)).
    ///
    /// The host calls this after its edits to tell the user which connections went. An
    /// [undo](Self::undo) of the edit connects them again, and a connection made again by an
    /// undo or by [`connect`](Self::connect) leaves the list. The list grows until this is
    /// called, by one entry per dropped connection.
    ///
    /// [`Node::outputs_for`]: super::Node::outputs_for
    pub fn take_dropped(&mut self) -> Vec<Connection> {
        mem::take(&mut self.dropped)
    }

    /// Derives the output schemas of `starts`, and of every node downstream of a schema that
    /// changed, in [`order`](Self::order). A connection out of a changed output that no longer
    /// fits is dropped. Returns the dropped connections, in the order they were dropped, and
    /// adds them to [`take_dropped`](Self::take_dropped)'s list. A dropped view wire is in neither:
    /// no undo brings it back, and the user didn't make it.
    ///
    /// A consumer whose optional input reads the changed output before its first reset starts
    /// over: the empty dataset it reads has other columns now, and no change would tell it.
    ///
    /// The order puts a node after everything feeding it, so each node is derived once, from
    /// its sources' final schemas. Dropping a connection only removes an edge, so the order
    /// computed at the start stays valid.
    pub(super) fn rederive(&mut self, starts: &[NodeId]) -> Vec<Connection> {
        let mut pending = vec![false; self.nodes.len()];
        // Most edits change no schema, because most nodes keep `outputs_for`'s default. Checking
        // the starts first skips sorting the whole graph for them, which would make loading a
        // workspace of n nodes cost O(n²).
        let mut any_changed = false;
        for &node in starts {
            if let Some(slot) = pending.get_mut(node.0)
                && !*slot
            {
                *slot = true;
                if self.derived_outputs(node) != self.current_outputs(node) {
                    any_changed = true;
                }
            }
        }
        if !any_changed {
            return Vec::new();
        }
        let mut dropped = Vec::new();
        for node in self.order() {
            let Some(slot) = pending.get_mut(node.0) else {
                continue;
            };
            if !*slot {
                continue;
            }
            *slot = false;
            let derived = self.derived_outputs(node);
            let Some(ports) = self.ports.get_mut(node.0) else {
                continue;
            };
            if ports.outputs == derived {
                continue;
            }
            ports.outputs = derived;
            for connection in wiring::consumer_connections(&self.ports, node) {
                // A feedback edge hands on the declared schema, which no edit changes, so it
                // still fits and its target derives the same (`wiring::fed_schema`).
                match connection.edge {
                    Edge::Forward | Edge::View => {}
                    Edge::Feedback => continue,
                }
                if let Some(slot) = pending.get_mut(connection.to.node.0) {
                    *slot = true;
                }
                if !self.fits(connection) {
                    wiring::disconnect(&mut self.ports, connection.to);
                    self.unplugged(connection.to);
                    if connection.edge.is_users() {
                        dropped.push(connection);
                    }
                } else if self.reads_empty(connection)
                    && let Some(inbox) = self.inboxes.get_mut(connection.to.node.0)
                {
                    inbox.rewired();
                }
            }
        }
        self.dropped.extend(dropped.iter().copied());
        dropped
    }

    /// Whether `connection` feeds an optional input from an output without a dataset, so the
    /// input reads as empty with the output's columns.
    fn reads_empty(&self, connection: Connection) -> bool {
        self.output(connection.from).is_none()
            && wiring::empty_input(&self.ports, connection.to).is_some()
    }

    /// The output schemas `node` has now. Empty if there is no such node.
    fn current_outputs(&self, node: NodeId) -> &[Schema] {
        self.ports
            .get(node.0)
            .map_or(&[], |ports| ports.outputs.as_slice())
    }

    /// The output schemas `node` has with what feeds its inputs now. Its declared ones while a
    /// required input is unconnected, or when what it derives doesn't satisfy them.
    fn derived_outputs(&self, node: NodeId) -> Vec<Schema> {
        let (Some(ports), Some(built)) = (
            self.ports.get(node.0),
            self.nodes.get(node.0).and_then(Option::as_ref),
        ) else {
            return Vec::new();
        };
        let declared = &ports.declared_outputs;
        wiring::input_schemas(&self.ports, node)
            .and_then(|inputs| with_declared_tags(built.outputs_for(&inputs), declared))
            .unwrap_or_else(|| declared.clone())
    }

    /// Whether the schema `connection` hands on satisfies what its input needs.
    fn fits(&self, connection: Connection) -> bool {
        let produced = wiring::fed_schema(&self.ports, connection.source());
        let required = wiring::input_slot(&self.ports, connection.to).map(|(schema, _)| schema);
        match (produced, required) {
            (Some(produced), Some(required)) => produced.satisfies(required).is_ok(),
            (None, _) | (_, None) => false,
        }
    }
}

/// Gives each derived schema its declared port's tags. `None` if `derived` doesn't have one
/// schema per declared port, or a schema doesn't satisfy its declared one.
///
/// The tags come from the declared ports because the host grants them (ADR 0031): a node that
/// passes its input through mustn't pass on a tag such as `orders` it wasn't granted.
fn with_declared_tags(derived: Vec<Schema>, declared: &[Schema]) -> Option<Vec<Schema>> {
    if derived.len() != declared.len() {
        return None;
    }
    let mut tagged = Vec::with_capacity(derived.len());
    for (schema, declared) in derived.into_iter().zip(declared) {
        let schema = Schema {
            tags: declared.tags.clone(),
            ..schema
        };
        if schema.satisfies(declared).is_err() {
            return None;
        }
        tagged.push(schema);
    }
    Some(tagged)
}
