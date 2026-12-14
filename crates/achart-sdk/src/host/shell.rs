//! The calls a shell changes the app with: windows, panels, charts, commands and the host's
//! screens (ADR 0064).
//!
//! The host takes them only from the shell, while it handles a button press or release, a key
//! press, typed text or one of its own commands, and answers each at once. During any other
//! message, and from any other plugin, it refuses them as [`ErrorKind::Denied`].
//!
//! ```
//! use achart_sdk::host::shell::call;
//! use achart_sdk::shell::{ShellCall, ShellCallAnswer};
//!
//! /// Opens a window, and returns its id, if the host opened one.
//! fn open_window() -> Option<u64> {
//!     match call(ShellCall::OpenWindow) {
//!         Ok(ShellCallAnswer::Window(window)) => Some(window.0),
//!         Ok(_) | Err(_) => None,
//!     }
//! }
//! ```

use achart_abi::HostRequest;
use achart_abi::shell::{ShellCall, ShellCallAnswer};
use achart_core::{ChartId, WindowId};

use super::{HostError, value};

#[cfg(doc)]
use super::ErrorKind;

/// Makes `call` and returns the host's answer, of the kind [`ShellCall::answer`] names: the
/// window Open window opened, the node of the panel Open panel opened, the chart Split chart
/// added, and [`ShellCallAnswer::Done`] for the other calls.
///
/// # Errors
///
/// The host's refusal: [`ErrorKind::Denied`] outside a press, a key, typed text or a command, or
/// for a panel plugin or command the last Installed didn't offer, and what the app refuses,
/// such as a window that doesn't exist. [`ErrorKind::Malformed`] for an answer that doesn't
/// decode, and [`ErrorKind::Failed`] natively, where there's no host.
pub fn call(call: ShellCall<'_>) -> Result<ShellCallAnswer, HostError> {
    let request = HostRequest::Shell(call);
    match call.answer() {
        ShellCallAnswer::Done => value::<()>(&request).map(|()| ShellCallAnswer::Done),
        ShellCallAnswer::Window(_) => {
            value::<u64>(&request).map(|id| ShellCallAnswer::Window(WindowId(id)))
        }
        ShellCallAnswer::Node(_) => value::<u64>(&request).map(ShellCallAnswer::Node),
        ShellCallAnswer::Chart(_) => {
            value::<u64>(&request).map(|id| ShellCallAnswer::Chart(ChartId(id)))
        }
    }
}
