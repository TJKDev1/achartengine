//! Hot reload: building a plugin's nodes again from a new module (ADR 0034).

use achart_core::{Graph, Node, NodeDescription, NodeError, NodeFactory, NodeId, ReplaceError};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Builds every node of kind `from` again as a node of kind `to`, with the same settings, and
/// puts each in its node's place, as a settings change does (ADR 0008). Returns the nodes it
/// built again, in the order of their ids.
///
/// A plugin node's kind names the module it runs, so the app reloads a plugin by giving its
/// factory the new module under a new kind and calling this. The journal records each node's
/// new description, and a replay or an undo builds the module each step ran, as long as the
/// factory still builds both kinds (ADR 0034). With `to` the same as `from`, the nodes are
/// built again from their own descriptions, which a replay can't tell apart from the module
/// they ran before.
///
/// Each node keeps its id and the connections whose ports the new node still has and whose
/// schemas still fit, and starts over, as after [`Graph::replace`]: the nodes it feeds update
/// with resets. The replaces are one group, so one [undo](Graph::undo) puts every node back.
///
/// # Errors
///
/// The factory fails to build one of the nodes. Every node is built before any is put in
/// place, so the graph is then left unchanged.
pub fn reload(
    graph: &mut Graph,
    from: &str,
    to: &str,
    factory: &mut dyn NodeFactory,
) -> Result<Vec<NodeId>, ReloadError> {
    let reloaded: Vec<(NodeId, NodeDescription)> = graph
        .descriptions()
        .filter(|(_, description)| description.kind == from)
        .map(|(node, description)| {
            let description = NodeDescription {
                kind: to.into(),
                settings: description.settings.clone(),
            };
            (node, description)
        })
        .collect();
    let built = reloaded
        .iter()
        .map(|(node, description)| {
            factory
                .build(description)
                .map_err(|error| ReloadError { node: *node, error })
        })
        .collect::<Result<Vec<_>, _>>()?;
    graph.begin_group();
    let replaced = reloaded
        .iter()
        .zip(built)
        .try_for_each(|((node, description), new)| put_in_place(graph, *node, description, new));
    graph.end_group();
    replaced?;
    Ok(reloaded.into_iter().map(|(node, _)| node).collect())
}

/// Why [`reload`] couldn't build a node again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReloadError {
    /// The node it couldn't build.
    pub node: NodeId,
    /// What the factory reported.
    pub error: NodeError,
}

impl fmt::Display for ReloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "couldn't build {} again: {}", self.node, self.error)
    }
}

impl core::error::Error for ReloadError {}

/// Puts `new`, built from `description`, in `node`'s place.
fn put_in_place(
    graph: &mut Graph,
    node: NodeId,
    description: &NodeDescription,
    new: Box<dyn Node>,
) -> Result<(), ReloadError> {
    let mut built = Some(new);
    let mut take_built = |_: &NodeDescription| {
        built.take().ok_or_else(|| NodeError {
            message: String::from("the node was already put in place"),
        })
    };
    graph
        .replace(node, description.clone(), &mut take_built)
        .map_err(|error| ReloadError {
            node,
            error: match error {
                ReplaceError::Build { error } => error,
                ReplaceError::NoSuchNode { .. } => NodeError {
                    message: String::from("the node left the graph during the reload"),
                },
            },
        })
}

#[cfg(test)]
mod tests;
