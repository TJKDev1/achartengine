//! What a source tells the host about where its data comes from (ADR 0064).
//!
//! A source that keeps a connection, such as an exchange's WebSocket, reports how it stands
//! with [`set_connection_state`], so the app's status bar can show `Connected`, `Reconnecting`
//! or `Offline` beside the charts the source feeds. Report it when it changes, not in every
//! update: each report costs a host call from the node's fuel. Until the first report the app
//! shows no state, and a report holds until the next one or until the node is rebuilt.
//!
//! ```
//! use achart_sdk::host::source::{self, ConnectionState};
//!
//! /// Called when the WebSocket opens.
//! fn opened() {
//!     // Natively there's no host, so the report goes nowhere.
//!     let _reported = source::set_connection_state(ConnectionState::Connected);
//! }
//! # opened();
//! ```

pub use achart_abi::ConnectionState;
use achart_abi::HostRequest;

use super::{HostError, finish};

/// Tells the host how the connection of a node, or of a source's
/// [quotes instance](crate::quotes), to where its data comes from stands.
///
/// # Errors
///
/// Why the host refused the call: [`ErrorKind::Denied`](super::ErrorKind::Denied) from a
/// catalog, a palette instance or the shell, which feed no chart.
pub fn set_connection_state(state: ConnectionState) -> Result<(), HostError> {
    finish(&HostRequest::ConnectionState(state))
}
