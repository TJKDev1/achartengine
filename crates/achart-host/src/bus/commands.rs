//! The commands the installed plugins offer, and the nodes that take the invocations
//! (ADR 0052).

use achart_abi::Commands;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::link::{Inbox, WeakInbox};

/// The commands one installed plugin offers, from [`Bus::commands`](super::Bus::commands).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginCommands {
    /// The plugin's id.
    pub plugin: String,
    /// Its commands, with their keybindings and menu entries.
    pub commands: Commands,
}

/// Why the bus refused to queue an invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvokeError {
    /// The plugin isn't installed, or its commands don't include the one invoked.
    UnknownCommand,
    /// The bus holds as many messages as it may until the next delivery.
    Full,
}

impl fmt::Display for InvokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownCommand => "the plugin offers no such command",
            Self::Full => "the bus holds as many messages as it may until the next delivery",
        })
    }
}

impl core::error::Error for InvokeError {}

/// The commands of the installed plugins, by plugin id.
#[derive(Debug, Default)]
pub(super) struct CommandRegistry(BTreeMap<String, Commands>);

impl CommandRegistry {
    /// Records the commands of `plugin`, in place of those it had. A plugin that offers none
    /// isn't listed.
    pub(super) fn install(&mut self, plugin: &str, commands: Commands) {
        if commands.is_empty() {
            self.0.remove(plugin);
        } else {
            self.0.insert(plugin.into(), commands);
        }
    }

    pub(super) fn remove(&mut self, plugin: &str) {
        self.0.remove(plugin);
    }

    /// Whether `plugin` offers the command `command`.
    pub(super) fn offers(&self, plugin: &str, command: &str) -> bool {
        self.0
            .get(plugin)
            .is_some_and(|commands| commands.command(command).is_some())
    }

    /// Every installed plugin's commands, by plugin id.
    pub(super) fn list(&self) -> Vec<PluginCommands> {
        self.0
            .iter()
            .map(|(plugin, commands)| PluginCommands {
                plugin: plugin.clone(),
                commands: commands.clone(),
            })
            .collect()
    }
}

/// A node's handle-commands call: the node takes the invocations of `plugin`'s commands.
#[derive(Debug)]
pub(super) struct Handler {
    plugin: String,
    inbox: WeakInbox,
    /// The id of the handle-commands call.
    id: u64,
}

impl Handler {
    pub(super) fn new(plugin: &str, inbox: &Inbox, id: u64) -> Self {
        Self {
            plugin: plugin.into(),
            inbox: inbox.downgrade(),
            id,
        }
    }

    /// Whether an invocation for `plugin`, sent to the node whose inbox is `node` or to every
    /// node if it's `None`, goes to this handler.
    pub(super) fn takes(&self, plugin: &str, node: Option<&WeakInbox>) -> bool {
        self.plugin == plugin && node.is_none_or(|node| node.same(&self.inbox))
    }

    /// Hands over `invocation`. Returns whether the handler still takes more.
    pub(super) fn receive(&self, invocation: &[u8]) -> bool {
        self.inbox
            .upgrade()
            .is_some_and(|inbox| inbox.push_invocation(self.id, invocation).is_ok())
    }

    /// Whether the node is still there and its call still takes invocations: the plugin
    /// hasn't forgotten it, and it hasn't failed.
    pub(super) fn is_handling(&self) -> bool {
        self.inbox
            .upgrade()
            .is_some_and(|inbox| inbox.is_serving(self.id))
    }
}
