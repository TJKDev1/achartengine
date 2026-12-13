//! Node descriptions: what a node is, in a form a journal or a workspace can store, and the
//! factory that builds nodes from them (ADR 0008).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::graph::{Node, NodeError, NodeId};

/// What a node is, so a host can build it again: its kind and its settings.
///
/// A node's settings are fixed when it is created. Changing them means building a new node
/// from a new description and putting it in the old one's place with
/// [`Graph::replace`](crate::Graph::replace).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeDescription {
    /// What builds the node: a plugin's id and role, or the name of a built-in node.
    pub kind: String,
    /// The node's settings, encoded as MessagePack like the plugin ABI's messages (ADR 0001).
    /// The engine stores and passes them on without reading them.
    pub settings: Vec<u8>,
    /// The settings version of the plugin's schema the settings were resolved for, from 1
    /// (ADR 0062). A plugin without a settings schema, and a built-in node, is at version 1.
    /// A load drops an undo history that names another version than the factory's
    /// ([`NodeFactory::settings_version`]).
    pub settings_version: u32,
}

/// Builds nodes from [`NodeDescription`]s. The host provides it, since only the host knows its
/// plugins and built-in nodes.
///
/// It must build the same node from the same description every time, whatever it built
/// before, so a replay gets the nodes the recorded run had. Any closure from a description to a
/// node is a factory that doesn't need the id.
pub trait NodeFactory {
    /// Builds the node `description` describes, to go in the graph as `node`.
    ///
    /// The graph tells the factory the id so a host can tie what it keeps for a node, such as
    /// the link that wakes a plugin's node when its host calls have results, to the node
    /// (ADR 0055). The node itself must not depend on the id: a node an edit fails to put in
    /// place is dropped, so the factory can't assume `node` holds it afterwards.
    ///
    /// # Errors
    ///
    /// The kind is unknown, or the settings don't fit it.
    fn build(
        &mut self,
        node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError>;

    /// The settings version the factory builds nodes of `kind` at now, or `None` if it doesn't
    /// know, such as for a kind it can't build (ADR 0062). A kind that names an older module of
    /// an installed plugin, such as `plugin#1` after a hot reload to `plugin#2` (ADR 0034),
    /// gives the installed plugin's version too, so a history that would build the older
    /// module from settings at an older version is dropped.
    ///
    /// [`Graph::load`](crate::Graph::load) and
    /// [`Graph::check_history`](crate::Graph::check_history) drop an undo history that names a
    /// description of `kind` at another version, and `None` skips the check for `kind`. The
    /// default knows no kind, so they check none.
    fn settings_version(&self, _kind: &str) -> Option<u32> {
        None
    }
}

impl<F> NodeFactory for F
where
    F: FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError>,
{
    fn build(
        &mut self,
        _node: NodeId,
        description: &NodeDescription,
    ) -> Result<Box<dyn Node>, NodeError> {
        self(description)
    }
}
