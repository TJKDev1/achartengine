//! The commands the installed plugins offer, and the nodes that take the invocations
//! (ADR 0052).

use achart_abi::commands::{Availability, Command};
use achart_abi::{Commands, InvalidSettings};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::link::{Inbox, WeakInbox};

/// The commands one installed plugin offers, from [`Bus::commands`](super::Bus::commands).
#[derive(Clone, Debug, PartialEq)]
pub struct PluginCommands {
    /// The plugin's id.
    pub plugin: String,
    /// Its commands, with their keybindings and menu entries.
    pub commands: Commands,
}

/// Who started an invocation of a command (ADR 0052, ADR 0074). The host keeps it while the
/// command runs, and plugins never see it.
///
/// While the shell runs one of its commands that a developer tool started, every shell host
/// call is Denied, so a developer tool can't open windows, set a chart's symbol or install a
/// plugin through a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvokedBy {
    /// The user, with a keybinding, a menu entry, the palette or a shell's Run command.
    User,
    /// The app, on its own.
    App,
    /// A developer tool on the developer control channel (ADR 0074).
    DeveloperTool,
}

impl InvokedBy {
    /// Whether the shell may make its host calls while it runs a command started this way.
    pub(crate) const fn lets_shell_act(self) -> bool {
        match self {
            Self::User | Self::App => true,
            Self::DeveloperTool => false,
        }
    }
}

/// Why the bus refused to queue an invocation.
#[derive(Clone, Debug, PartialEq)]
pub enum InvokeError {
    /// The plugin isn't installed, or its commands don't include the one invoked.
    UnknownCommand,
    /// The invocation carried arguments, but the command declares no parameters (ADR 0075).
    UnexpectedArguments,
    /// The invocation's arguments don't fit the command's parameters (ADR 0075).
    InvalidArguments(InvalidSettings),
    /// The bus holds as many messages as it may until the next delivery.
    Full,
    /// The user started it, but its plugin reported it disabled or hidden (ADR 0078).
    Unavailable(Availability),
}

impl fmt::Display for InvokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCommand => f.write_str("the plugin offers no such command"),
            Self::UnexpectedArguments => f.write_str("the command takes no arguments"),
            Self::InvalidArguments(invalid) => write!(f, "invalid command arguments: {invalid}"),
            Self::Full => {
                f.write_str("the bus holds as many messages as it may until the next delivery")
            }
            Self::Unavailable(availability) => {
                write!(f, "the plugin reported the command {availability}")
            }
        }
    }
}

impl core::error::Error for InvokeError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::InvalidArguments(invalid) => Some(invalid),
            Self::UnknownCommand
            | Self::UnexpectedArguments
            | Self::Full
            | Self::Unavailable(_) => None,
        }
    }
}

/// Why the bus refused a plugin's report of a command's state (ADR 0078).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NotAToggle;

/// Why the bus refused a plugin's report of a command's availability: the plugin's installed
/// commands have no command of that id (ADR 0078).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoSuchCommand;

/// The latest report of something about each command, by plugin id and then command id: a
/// toggle's state, or a command's availability (ADR 0078). Nested, so reading one takes no
/// allocation: the app reads every command's after each step.
#[derive(Debug)]
pub(super) struct CommandReports<T>(BTreeMap<String, BTreeMap<String, Reported<T>>>);

impl<T> Default for CommandReports<T> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

/// A plugin's report of `value` for one of its commands, from the instance with `from`, which
/// had failed `failures` times when it reported.
#[derive(Debug)]
struct Reported<T> {
    value: T,
    from: WeakInbox,
    failures: u64,
}

impl<T: Copy> CommandReports<T> {
    /// Records `value` for `command` of `plugin`, as the instance with `from` reported, in
    /// place of any earlier report from any of the plugin's instances.
    pub(super) fn report(&mut self, plugin: &str, command: &str, value: T, from: &Inbox) {
        let reported = Reported {
            value,
            from: from.downgrade(),
            failures: from.failures(),
        };
        self.0
            .entry(plugin.into())
            .or_default()
            .insert(command.into(), reported);
    }

    /// The value reported for `command` of `plugin`, or `None` if no report holds: none
    /// arrived, or the instance that made the latest one is gone or has failed since.
    pub(super) fn get(&self, plugin: &str, command: &str) -> Option<T> {
        let reported = self.0.get(plugin)?.get(command)?;
        let from = reported.from.upgrade()?;
        (from.failures() == reported.failures).then_some(reported.value)
    }

    /// Forgets every report of `plugin`, whose commands the app installed again or removed.
    pub(super) fn forget(&mut self, plugin: &str) {
        self.0.remove(plugin);
    }
}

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

    /// The command `command` that `plugin` offers, if it is installed and declares it.
    pub(super) fn command(&self, plugin: &str, command: &str) -> Option<&Command> {
        self.0.get(plugin)?.command(command)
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
