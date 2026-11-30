//! Node descriptions: what a node is, in a form a journal or a workspace can store, and the
//! factory that builds nodes from them (ADR 0008).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::graph::{Node, NodeError};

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
}

/// Builds nodes from [`NodeDescription`]s. The host provides it, since only the host knows its
/// plugins and built-in nodes.
///
/// It must build the same node from the same description every time, whatever it built
/// before, so a replay gets the nodes the recorded run had. Any closure from a description to a
/// node is a factory.
pub trait NodeFactory {
    /// Builds the node `description` describes.
    ///
    /// # Errors
    ///
    /// The kind is unknown, or the settings don't fit it.
    fn build(&mut self, description: &NodeDescription) -> Result<Box<dyn Node>, NodeError>;
}

impl<F> NodeFactory for F
where
    F: FnMut(&NodeDescription) -> Result<Box<dyn Node>, NodeError>,
{
    fn build(&mut self, description: &NodeDescription) -> Result<Box<dyn Node>, NodeError> {
        self(description)
    }
}
