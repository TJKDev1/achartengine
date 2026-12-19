//! A plan step that runs a plugin's toggle, and how undo takes it back (#512, ADR 0075).
//!
//! A plugin's command reaches its node, whose state the graph's undo can't restore. A toggle
//! flips what its node holds each time it runs (ADR 0078), so running it again takes it back, and
//! running it once more makes it again. So a plan step that runs a plugin's toggle records an app
//! edit whose `apply` and `take_back` are the same bytes: the plugin, the command, its arguments
//! and the nodes it went to. When [`Host::undo`], [`Host::redo`] or a plan's abandon walks the
//! edit, the host invokes the toggle on those nodes again and leaves the edit out of the app edits
//! it returns, so an app never sees one.
//!
//! The bytes are netstrings, as the windows' app edits are: [`TAG`], the plugin's id, the
//! command's id, the arguments as Init's settings encode or empty for none, then each node's
//! index in decimal. Saved histories keep them, so this tag's layout can't change; a change takes
//! a new tag.

use achart_abi::commands::Invocation;
use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{AppEdit, NodeId, UndoError, Walked};
use achart_host::{InvokeError, InvokedBy};

use super::Host;
use crate::windows::edit::{netstring, next};

/// What the app edit of a plan's toggle step starts with: whose bytes they are, and their
/// version.
const TAG: &[u8] = b"achart-desktop.toggle.1";

/// A plugin's toggle as a plan step ran it.
#[derive(Clone, Debug, PartialEq)]
struct ToggleEdit {
    plugin: String,
    invocation: Invocation,
    nodes: Vec<NodeId>,
}

impl Host {
    /// Runs a plan's step that invokes `invocation` of a toggle of `plugin` on each of `nodes`,
    /// started by the user, and records the app edit that runs it again when the step is undone,
    /// redone or abandoned (#512). Call it inside the plan's open group.
    ///
    /// The edit names the nodes the invocation was queued for, even when a later node refuses
    /// it, so an abandon takes back what did go out.
    ///
    /// # Errors
    ///
    /// What [`Bus::invoke_node`](achart_host::Bus::invoke_node) reports for the first node that
    /// refuses the invocation, and [`InvokeError::UnknownCommand`] for a node with no live link,
    /// such as one whose plugin failed. [`InvokeError::Full`] if the arguments don't encode, as
    /// the bus reports them, before any node gets the invocation.
    pub(crate) fn run_toggle_step(
        &mut self,
        plugin: &str,
        invocation: &Invocation,
        nodes: &[NodeId],
    ) -> Result<(), InvokeError> {
        let mut edit = ToggleEdit {
            plugin: plugin.to_owned(),
            invocation: invocation.clone(),
            nodes: nodes.to_vec(),
        };
        // An edit that can't be written couldn't be taken back, so nothing goes out.
        edit.encode().ok_or(InvokeError::Full)?;
        let mut refused = None;
        let mut queued = Vec::new();
        for &node in nodes {
            if let Err(error) = self.invoke_on(plugin, node, invocation, InvokedBy::User) {
                refused = Some(error);
                break;
            }
            queued.push(node);
        }
        edit.nodes = queued;
        if let (false, Some(bytes)) = (edit.nodes.is_empty(), edit.encode()) {
            self.graph.app_edit(AppEdit {
                apply: bytes.clone(),
                take_back: bytes,
            });
        }
        refused.map_or(Ok(()), Err)
    }

    /// Runs again, with `by`, each plan toggle among the app edits an undo or a redo gave, and
    /// returns the walk without them.
    pub(crate) fn rerun_walked_toggles(
        &self,
        walked: Result<Walked, UndoError>,
        by: InvokedBy,
    ) -> Result<Walked, UndoError> {
        match walked {
            Ok(Walked::Step { app_edits, label }) => Ok(Walked::Step {
                app_edits: self.rerun_toggles(app_edits, by),
                label,
            }),
            // `Walked` is non-exhaustive; nothing else carries app edits.
            Ok(other) => Ok(other),
            Err(error) => Err(self.rerun_failed_walk_toggles(error, by)),
        }
    }

    /// Runs again, with `by`, the plan toggles among the app edits a walk made before it failed,
    /// and returns the error without them.
    pub(crate) fn rerun_failed_walk_toggles(&self, error: UndoError, by: InvokedBy) -> UndoError {
        match error {
            UndoError::Diverged { edit, app_edits } => UndoError::Diverged {
                edit,
                app_edits: self.rerun_toggles(app_edits, by),
            },
            // Nothing changed, so there is nothing to run again.
            UndoError::Build { .. } | UndoError::OtherPorts { .. } => error,
        }
    }

    /// Returns the app edits of `app_edits` that aren't plan toggles, in order, after running
    /// each toggle again with `by` on the nodes it names that are still there.
    ///
    /// A node that's gone, or a bus that is full, leaves that node's toggle as it is: the walk
    /// has already happened, and the app learns of an invocation that reached no node through
    /// [`Host::take_unreached`].
    pub(crate) fn rerun_toggles(&self, app_edits: Vec<Vec<u8>>, by: InvokedBy) -> Vec<Vec<u8>> {
        let mut others = Vec::new();
        for bytes in app_edits {
            let Some(edit) = ToggleEdit::decode(&bytes) else {
                others.push(bytes);
                continue;
            };
            for &node in &edit.nodes {
                // See above: a refusal leaves the toggle as it is.
                let _refused = self.invoke_on(&edit.plugin, node, &edit.invocation, by);
            }
        }
        others
    }

    /// Queues `invocation` of `plugin`'s command for `node`, started by `by`.
    fn invoke_on(
        &self,
        plugin: &str,
        node: NodeId,
        invocation: &Invocation,
        by: InvokedBy,
    ) -> Result<(), InvokeError> {
        // A node with no live link takes no command, which the bus reports as it reports a node
        // that doesn't know the command.
        let link = self.node_link(node).ok_or(InvokeError::UnknownCommand)?;
        self.bus.invoke_node(plugin, link, invocation, by)
    }
}

impl ToggleEdit {
    /// The edit's bytes, or `None` if its arguments don't encode.
    fn encode(&self) -> Option<Vec<u8>> {
        let arguments = match &self.invocation.arguments {
            Some(arguments) => arguments.encode().ok()?,
            None => Vec::new(),
        };
        let mut bytes = Vec::new();
        netstring(&mut bytes, TAG);
        netstring(&mut bytes, self.plugin.as_bytes());
        netstring(&mut bytes, self.invocation.command.as_bytes());
        netstring(&mut bytes, &arguments);
        for node in &self.nodes {
            netstring(&mut bytes, node.index().to_string().as_bytes());
        }
        Some(bytes)
    }

    /// The edit [`encode`](Self::encode) wrote, or `None` if `bytes` aren't one.
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut rest = bytes;
        if next(&mut rest)? != TAG {
            return None;
        }
        let plugin = std::str::from_utf8(next(&mut rest)?).ok()?.to_owned();
        let command = std::str::from_utf8(next(&mut rest)?).ok()?.to_owned();
        let arguments = match next(&mut rest)? {
            [] => None,
            encoded => Some(Settings::decode(encoded).ok()?),
        };
        let mut nodes = Vec::new();
        while !rest.is_empty() {
            let index = std::str::from_utf8(next(&mut rest)?).ok()?.parse().ok()?;
            nodes.push(NodeId::from_index(index));
        }
        Some(Self {
            plugin,
            invocation: Invocation {
                command,
                point: None,
                arguments,
            },
            nodes,
        })
    }
}

#[cfg(test)]
mod tests;
