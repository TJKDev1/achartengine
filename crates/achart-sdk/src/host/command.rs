//! The commands the app runs, of those the plugin offers (ADR 0052, ADR 0075).
//!
//! The plugin declares its commands in `compute_plugin!` with `commands = COMMANDS`, and the
//! app lists them, binds them to keys and puts them in menus. When the user runs one, it
//! reaches every node of the plugin that called [`handle`], or one node from that node's own
//! menu, as an [`Invocation`] after the step. A command that declares parameters may also
//! receive [`Invocation::arguments`]; when invoked without them, such as from a keybinding,
//! `arguments` is `None` and the plugin uses the schema's defaults. The host wakes the node
//! then.
//!
//! A node calls [`handle`] once, when it's built, keeps the [`Handling`], and acts on the
//! invocations it brings in each update:
//!
//! ```
//! use achart_sdk::host::command::{self, Handling};
//!
//! struct Marker {
//!     commands: Option<Handling>,
//!     marks: usize,
//! }
//!
//! impl Marker {
//!     fn new() -> Self {
//!         // Natively there's no host, so the node runs without commands.
//!         Self { commands: command::handle().ok(), marks: 0 }
//!     }
//!
//!     /// Called in each update.
//!     fn run_commands(&mut self) {
//!         let Some(commands) = &mut self.commands else { return };
//!         while let Some(Ok(invocation)) = commands.next_invocation() {
//!             if invocation.command == "mark" {
//!                 self.marks += 1;
//!             }
//!         }
//!     }
//! }
//! # Marker::new().run_commands();
//! ```
//!
//! What a node does with an invocation is journaled with its changes, so a replay gives the
//! same outputs without the app running the command again.
//!
//! A command flagged [`CommandFlags::TOGGLE`](achart_abi::commands::CommandFlags::TOGGLE)
//! turns something on or off. Its plugin tells the host whether it is on with
//! [`set_state`], once after it's built and again each time the state changes, so the app's
//! menus and command palette can mark it (ADR 0078). Until the first report, and after the
//! instance that made it fails or goes, the app shows no mark.
//!
//! A command that has nothing to act on, such as "Toggle tools" with no tool plugin installed,
//! can be greyed or taken out of the menus with [`set_availability`], on the same terms: the
//! report holds while the instance that made it runs, and the command is enabled again after
//! (ADR 0078). The user can't run a disabled or hidden command.

pub use achart_abi::commands::{Availability, ChartPoint, Invocation};
use achart_abi::{CallValue, HostRequest};

use super::{HostError, abandon, finish, malformed, results, start_pending};

/// Starts taking the commands the app runs. Keep the [`Handling`] in the node and read its
/// invocations in each update; dropping it stops them.
///
/// # Errors
///
/// Why the host refused the call, such as [`ErrorKind::Denied`](super::ErrorKind::Denied) if
/// the plugin declares no command, or [`ErrorKind::Malformed`](super::ErrorKind::Malformed) if
/// the node already handles them.
pub fn handle() -> Result<Handling, HostError> {
    let id = start_pending(&HostRequest::HandleCommands, results::Kind::Subscription)?;
    Ok(Handling::waiting_for(id))
}

/// Tells the host whether `command`, one of the plugin's toggles, is `on` (ADR 0078). Call it
/// when the state changes, not in every update: each call costs a host call from the node's
/// fuel.
///
/// # Errors
///
/// Why the host refused the call: [`ErrorKind::Malformed`](super::ErrorKind::Malformed) if
/// the plugin declares no toggle command `command`, or
/// [`ErrorKind::Denied`](super::ErrorKind::Denied) from a catalog or a palette instance, or
/// [`ErrorKind::Failed`](super::ErrorKind::Failed) from a host that keeps no command states.
pub fn set_state(command: &str, on: bool) -> Result<(), HostError> {
    finish(&HostRequest::CommandState { command, on })
}

/// Tells the host whether the user can see and run `command`, one of the plugin's commands.
/// Call it each time that changes, as with [`set_state`].
///
/// [`Availability::Disabled`] greys the command in the menus and the rail and leaves it out of
/// the command palette. [`Availability::Hidden`] leaves it out of all three.
///
/// ```
/// use achart_sdk::host::command::{self, Availability};
///
/// /// Hides "Toggle tools" while no tool plugin is installed.
/// fn show_tools_command(tools_installed: bool) {
///     let availability = if tools_installed { Availability::Enabled } else { Availability::Hidden };
///     // Natively there's no host, so the call fails and changes nothing.
///     let _reported = command::set_availability("toggle-tools", availability);
/// }
/// # show_tools_command(false);
/// ```
///
/// # Errors
///
/// As [`set_state`], with [`ErrorKind::Malformed`](super::ErrorKind::Malformed) if the plugin
/// declares no command `command`.
pub fn set_availability(command: &str, availability: Availability) -> Result<(), HostError> {
    finish(&HostRequest::CommandAvailability {
        command,
        availability,
    })
}

/// The commands the app runs on the node, from [`handle`].
#[must_use = "the invocations arrive through it, and dropping it stops them"]
#[derive(Debug)]
pub struct Handling {
    id: u64,
    /// Whether [`next_invocation`](Self::next_invocation) has returned the failure that ended
    /// it.
    ended: bool,
}

impl Handling {
    /// The handling of handle-commands call `id`, which the host answered Pending.
    pub(super) fn waiting_for(id: u64) -> Self {
        Self { id, ended: false }
    }

    /// The oldest invocation that has arrived and hasn't been read, or `None` if there's none
    /// now. A failure, such as [`ErrorKind::TooLarge`](super::ErrorKind::TooLarge) when the
    /// node fell behind, ends the handling, and it returns `None` for good after it. The
    /// commands the app runs later reach the node again once it calls [`handle`] again.
    pub fn next_invocation(&mut self) -> Option<Result<Invocation, HostError>> {
        if self.ended {
            return None;
        }
        let invocation = results::take_event(self.id)?.and_then(|bytes| {
            Invocation::decode(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the invocation: {error}")))
        });
        if invocation.is_err() {
            self.ended = true;
            // An invocation that doesn't decode ends the handling here, so stop the host
            // sending more. After the host's own failure this does nothing.
            abandon(self.id, results::Kind::Subscription);
        }
        Some(invocation)
    }

    /// Whether a failure has ended the handling.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.ended
    }
}

impl Drop for Handling {
    fn drop(&mut self) {
        abandon(self.id, results::Kind::Subscription);
    }
}
