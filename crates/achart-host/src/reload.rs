//! Hot reload: building a plugin's nodes again from a new module (ADR 0034).

use achart_core::{Graph, Node, NodeDescription, NodeError, NodeFactory, NodeId, ReplaceError};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Builds every node of kind `from` again as kind `to`, with the same settings, and puts each
/// in its node's place, as a settings change does (ADR 0008). Returns the rebuilt nodes in id
/// order.
///
/// A plugin node's kind names its module, so give the factory the new module under a new kind
/// and pass both kinds here. The journal records the new descriptions, so a replay or an undo
/// builds the module each step ran, as long as the factory still builds both kinds
/// (ADR 0034). If `to` is `from`, a replay can't tell the old module from the new one.
///
/// Each node keeps its settings and their settings version, so the new module must read them
/// as the old one did. A new module at another settings version needs its nodes' settings
/// migrated and the nodes rebuilt outside the undo history instead, after which the host
/// drops a history that names the old version with [`Graph::check_history`] (ADR 0062). The
/// host calls that check after any reload, since only the factory knows the versions.
///
/// Each node keeps its id and the connections that still fit, and starts over, as after
/// [`Graph::replace`]. The replaces are one group, so one [undo](Graph::undo) puts every node
/// back. Each rebuilt node has a new link and so a new [`Meter`](crate::Meter): the app gets
/// it from the factory's new link and gives it the clock again.
///
/// # Errors
///
/// [`ReloadError::OtherSettingsVersion`] if the factory builds `to` at another settings version
/// than a node's settings are at, and [`ReloadError::Build`] if it can't build one of the
/// nodes. Both are found before any node is put in place, and replacing a node the graph holds
/// can't fail, so the graph is then left unchanged.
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
                settings_version: description.settings_version,
            };
            (node, description)
        })
        .collect();
    if let Some(installed) = factory.settings_version(to)
        && let Some((node, description)) = reloaded
            .iter()
            .find(|(_, description)| description.settings_version != installed)
    {
        return Err(ReloadError::OtherSettingsVersion {
            node: *node,
            saved: description.settings_version,
            installed,
        });
    }
    let built = reloaded
        .iter()
        .map(|(node, description)| {
            factory
                .build(*node, description)
                .map_err(|error| ReloadError::Build { node: *node, error })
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
pub enum ReloadError {
    /// The factory couldn't build `node` again.
    Build {
        /// The node.
        node: NodeId,
        /// What the factory reported.
        error: NodeError,
    },
    /// The factory builds the new kind at settings version `installed`, and `node`'s settings
    /// are at `saved`, so the new module would read them otherwise (ADR 0062).
    OtherSettingsVersion {
        /// The first node at another version.
        node: NodeId,
        /// The settings version of its settings.
        saved: u32,
        /// The settings version the factory builds the new kind at.
        installed: u32,
    },
}

impl fmt::Display for ReloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build { node, error } => write!(f, "couldn't build {node} again: {error}"),
            Self::OtherSettingsVersion {
                node,
                saved,
                installed,
            } => write!(
                f,
                "can't build {node} again at settings version {installed}, since its settings \
                 are at version {saved}"
            ),
        }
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
        .map_err(|error| ReloadError::Build {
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
