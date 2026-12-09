//! Drawings on a chart, such as trendlines: which tool made each and the state it saved
//! (ADR 0038).
//!
//! The graph keeps them so that drawing edits share the undo history and the journal with the
//! host's other edits. It stores a drawing's state without reading it, as it does a node's
//! settings: only the tool that made it knows what the bytes mean.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// A drawing on a chart, by the id the graph gave it.
///
/// Ids go up in the order drawings are added and aren't handed out again. A drawing an undo puts
/// back gets its old id, and with it its old place in the drawing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawingId(pub u64);

impl fmt::Display for DrawingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "drawing {}", self.0)
    }
}

/// A drawing: the tool that made it and the state the tool saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drawing {
    /// The tool, by its kind, such as `trendline`. A host turns it into the tool that reads
    /// [`state`](Self::state), as a factory turns a node's kind into a node.
    pub tool: String,
    /// The tool's state, encoded as MessagePack by the tool, as a workspace saves it.
    pub state: Vec<u8>,
}
