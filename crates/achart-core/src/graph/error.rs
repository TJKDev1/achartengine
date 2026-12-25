//! Why a graph operation failed: one error type per [`Graph`](super::Graph) method that can
//! fail.

use alloc::vec::Vec;
use core::fmt;

use super::{InputPort, NodeError, NodeId, OutputPort};
use crate::dataset::EditError;
use crate::journal::HostEdit;
use crate::schema::SchemaMismatch;

/// Why the graph refused a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectError {
    /// The output port doesn't exist.
    NoSuchOutput {
        /// The port asked for.
        output: OutputPort,
    },
    /// The input port doesn't exist.
    NoSuchInput {
        /// The port asked for.
        input: InputPort,
    },
    /// The input port already has a connection of the user's. A view wire
    /// ([`Graph::connect_view`](super::Graph::connect_view)) gives way instead.
    InputTaken {
        /// The input that already has a source.
        input: InputPort,
    },
    /// A view wire ([`Graph::connect_view`](super::Graph::connect_view)) only goes into a node
    /// without outputs and without a feedback edge into it, such as a panel, so that no other node
    /// depends on it.
    NotForViews {
        /// The input port of a node that has an output or a feedback edge into it.
        input: InputPort,
    },
    /// A view wire only goes into a node whose inputs are all
    /// [optional](super::Node::input_is_optional). A node waits while any required input has no
    /// rows, so a panel would go on showing the rows of the source before, such as another
    /// account's.
    ViewIntoRequired {
        /// The first input port of the node that isn't optional, whichever the wire was for.
        input: InputPort,
    },
    /// The output doesn't produce what the input needs.
    Mismatch {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
        /// What is missing or has the wrong type.
        mismatch: SchemaMismatch,
    },
    /// The connection would make the order the nodes run in a loop: over a forward edge, the
    /// input's node already runs before the output's, directly or through others; over a
    /// feedback edge, the output's node already runs before the input's, or they are the same
    /// node.
    Cycle {
        /// The output port.
        from: OutputPort,
        /// The input port.
        to: InputPort,
    },
    /// A feedback edge needs an empty dataset of the output's declared schema to hand on before
    /// the output's first reset, and the schema can't describe one: it has no column of its
    /// key's type, or two columns share a name (ADR 0042).
    NoEmptyDataset {
        /// The output port.
        from: OutputPort,
    },
    /// A feedback edge needs an output keyed by time, since the graph tells whether a change
    /// fed back carries history by its rows' dates (ADR 0047).
    NotKeyedByTime {
        /// The output port.
        from: OutputPort,
    },
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchOutput { output } => write!(f, "there is no {output}"),
            Self::NoSuchInput { input } => write!(f, "there is no {input}"),
            Self::InputTaken { input } => write!(f, "{input} is already connected"),
            Self::NotForViews { input } => write!(
                f,
                "{input} can't have a view wire: its node has outputs or a feedback edge into it"
            ),
            Self::ViewIntoRequired { input } => write!(
                f,
                "{input} isn't optional, so its node can't have a view wire: while the input has no \
                 rows, the node would keep what it showed before"
            ),
            Self::Mismatch { from, to, mismatch } => {
                write!(f, "can't feed {from} into {to}: the output {mismatch}")
            }
            Self::Cycle { from, to } => {
                write!(f, "feeding {from} into {to} would make a cycle")
            }
            Self::NoEmptyDataset { from } => write!(
                f,
                "{from} can't feed a feedback edge: its schema can't describe an empty dataset \
                 to read before its first reset"
            ),
            Self::NotKeyedByTime { from } => write!(
                f,
                "{from} can't feed a feedback edge: it isn't keyed by time, so the graph can't \
                 tell its history from new rows"
            ),
        }
    }
}

impl core::error::Error for ConnectError {}

/// Why a node failed in [`Graph::step`](super::Graph::step).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// A node returned an error.
    Node {
        /// The node that failed.
        node: NodeId,
        /// What the node reported.
        error: NodeError,
    },
    /// A node returned a different number of change lists than it has output ports.
    WrongOutputCount {
        /// The node that returned them.
        node: NodeId,
        /// Number of output ports.
        expected: usize,
        /// Number of change lists returned.
        found: usize,
    },
    /// A node reset an output to a dataset that doesn't match the schema it declared for it.
    OutputMismatch {
        /// The output that doesn't match.
        output: OutputPort,
        /// What is missing or has the wrong type.
        mismatch: SchemaMismatch,
    },
    /// A node sent a change other than a reset on an output that has no dataset yet. Compare
    /// [`UnansweredReset`](Self::UnansweredReset), where the node was starting over.
    MissingReset {
        /// The output.
        output: OutputPort,
    },
    /// A node that was [starting over](super::Context::starting_over) began this output with a
    /// change other than a reset, though the output may already have a dataset.
    UnansweredReset {
        /// The output.
        output: OutputPort,
    },
    /// A node sent a change that doesn't fit its output's dataset.
    Edit {
        /// The output.
        output: OutputPort,
        /// Why the change doesn't fit.
        error: EditError,
    },
}

impl RunError {
    /// The node that failed.
    #[must_use]
    pub const fn node(&self) -> NodeId {
        match self {
            Self::Node { node, .. } | Self::WrongOutputCount { node, .. } => *node,
            Self::OutputMismatch { output, .. }
            | Self::MissingReset { output }
            | Self::UnansweredReset { output }
            | Self::Edit { output, .. } => output.node,
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node { node, error } => write!(f, "{node} failed: {error}"),
            Self::WrongOutputCount {
                node,
                expected,
                found,
            } => write!(
                f,
                "{node} returned {found} change lists for {expected} output ports"
            ),
            Self::OutputMismatch { output, mismatch } => {
                write!(
                    f,
                    "{output} doesn't match its declared schema: it {mismatch}"
                )
            }
            Self::MissingReset { output } => {
                write!(f, "{output} was changed before its first reset")
            }
            Self::UnansweredReset { output } => write!(
                f,
                "{output} didn't start with a reset, which its node had to send after getting resets"
            ),
            Self::Edit { output, error } => write!(f, "{output} can't take the change: {error}"),
        }
    }
}

impl core::error::Error for RunError {}

/// Why [`Graph::replace`](super::Graph::replace) couldn't replace a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplaceError {
    /// There is no such node.
    NoSuchNode {
        /// The node asked for.
        node: NodeId,
    },
    /// The factory couldn't build the new node.
    Build {
        /// What the factory reported.
        error: NodeError,
    },
}

impl fmt::Display for ReplaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchNode { node } => write!(f, "there is no {node}"),
            Self::Build { error } => write!(f, "can't build the new node: {error}"),
        }
    }
}

impl core::error::Error for ReplaceError {}

/// Why [`Graph::restart`](super::Graph::restart) couldn't restart a node. Nothing changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestartError {
    /// There is no such node.
    NoSuchNode {
        /// The node asked for.
        node: NodeId,
    },
    /// The factory couldn't build a node of the restarted set again.
    Build {
        /// The node it couldn't build.
        node: NodeId,
        /// What the factory reported.
        error: NodeError,
    },
    /// The factory built a node of the restarted set with other ports than it had, so its
    /// connections might not fit.
    OtherPorts {
        /// The node built with other ports.
        node: NodeId,
    },
}

impl fmt::Display for RestartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchNode { node } => write!(f, "there is no {node}"),
            Self::Build { node, error } => write!(f, "can't build {node} again: {error}"),
            Self::OtherPorts { node } => write!(
                f,
                "can't restart {node}, because the factory built it with other ports than before"
            ),
        }
    }
}

impl core::error::Error for RestartError {}

/// Why [`Graph::replay`](super::Graph::replay) couldn't repeat a step.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplayError {
    /// The factory couldn't build a recorded node.
    Build {
        /// What the factory reported.
        error: NodeError,
    },
    /// A recorded edit can't be applied, because this graph differs from the recorded one.
    /// It didn't start empty, or the steps came out of order.
    Diverged {
        /// The edit.
        edit: HostEdit,
    },
    /// A recorded restart's factory built a node with other ports than the node it stands for,
    /// so its connections might not fit. The restart put no node in place.
    OtherPorts {
        /// The edit.
        edit: HostEdit,
    },
    /// Nodes failed while the step ran, as in [`Graph::step`](super::Graph::step).
    Run(Vec<RunError>),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build { error } => write!(f, "can't build a recorded node: {error}"),
            Self::Diverged { edit } => {
                write!(f, "can't {edit}, so this isn't the graph that was recorded")
            }
            Self::OtherPorts { edit } => write!(
                f,
                "can't {edit}, because the factory built a node with other ports than before"
            ),
            Self::Run(errors) => {
                for (i, error) in errors.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "{error}")?;
                }
                Ok(())
            }
        }
    }
}

impl core::error::Error for ReplayError {}

/// Why [`Graph::undo`](super::Graph::undo) or [`Graph::redo`](super::Graph::redo) stopped.
///
/// Apart from [`Diverged`](Self::Diverged), nothing changed: the graph, the journal and the
/// history are as they were.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoError {
    /// The factory couldn't build the node an edit puts in place.
    Build {
        /// The edit.
        edit: HostEdit,
        /// What the factory reported.
        error: NodeError,
    },
    /// The factory built the node an edit puts in place with other ports than the node had
    /// before, so the edits after it might not fit.
    OtherPorts {
        /// The edit.
        edit: HostEdit,
    },
    /// An edit didn't fit the graph, though the history matched it. This happens after a load,
    /// when the factory builds a node with other ports than the saved graph had, and would be a
    /// bug in the graph otherwise. The edits before it stay made, and the history is cleared,
    /// since it no longer matches the graph.
    Diverged {
        /// The edit.
        edit: HostEdit,
        /// The bytes of the app edits the step walked before `edit`, in the order to apply
        /// them, as [`Walked::Step`](super::Walked::Step) gives them. The app applies them to
        /// stay in step with the graph.
        app_edits: Vec<Vec<u8>>,
    },
}

impl fmt::Display for UndoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build { edit, error } => write!(f, "can't {edit}: {error}"),
            Self::OtherPorts { edit } => write!(
                f,
                "can't {edit}, because the factory built a node with other ports than before"
            ),
            Self::Diverged { edit, .. } => write!(
                f,
                "can't {edit}, because the undo history doesn't match the graph, so it was cleared"
            ),
        }
    }
}

impl core::error::Error for UndoError {}
