//! Calls to the host, as ordinary functions (ADR 0014).
//!
//! A plugin calls these while it answers the host, from its node's
//! [`update`](achart_core::Node::update) or the function that builds the node. The SDK
//! encodes the call, passes it to the host through the `achart::host_call` import, and reads
//! the answer, so a plugin never handles pointers or MessagePack.
//!
//! There's no host when a plugin's tests run natively, so there the calls do nothing.

use achart_abi::HostRequest;

pub use achart_abi::LogLevel;

/// Adds a line to the node's log, which the app can show. It needs no permission.
///
/// ```
/// use achart_sdk::host::{LogLevel, log};
///
/// log(LogLevel::Info, "warming up: 20 bars to go");
/// ```
///
/// Logging never fails the node: a line the host refuses, such as one that makes the call
/// longer than the 64 KiB the host reads, is dropped.
pub fn log(level: LogLevel, message: &str) {
    let Ok(request) = (HostRequest::Log { level, message }).encode() else {
        return;
    };
    // The answer is Done or why the host refused the line, and a log line has no one to tell.
    let _answer = send(&request);
}

/// Sends an encoded host call and returns the host's encoded answer, or `None` if the plugin
/// has no memory left for the call.
#[cfg(target_arch = "wasm32")]
fn send(request: &[u8]) -> Option<Vec<u8>> {
    crate::export::call_host(request)
}

/// Natively there's no host to send the call to.
#[cfg(not(target_arch = "wasm32"))]
fn send(_request: &[u8]) -> Option<Vec<u8>> {
    None
}
