//! Calls to the host, as ordinary functions (ADR 0014).
//!
//! A plugin calls these while it answers the host, from its node's
//! [`update`](achart_core::Node::update) or the function that builds the node. The SDK
//! encodes the call, passes it to the host through the `achart::host_call` import, and reads
//! the answer, so a plugin never handles pointers or MessagePack.
//!
//! A call the host answers at once, such as [`log`], returns its answer. A call that needs I/O,
//! such as [`storage::get`], returns a [`Token`] at once, and its result arrives with a later
//! update, where the node takes it from the token (ADR 0021). There's no async: the node keeps
//! the token and checks it each update.
//!
//! There's no host when a plugin's tests run natively, so there [`log`] does nothing and the
//! calls that need I/O fail with [`ErrorKind::Failed`].

use core::fmt;
use core::marker::PhantomData;

use achart_abi::{CallValue, HostRequest, HostResponse};

pub use achart_abi::{ErrorKind, HostError, LogLevel};

pub(crate) mod results;
pub mod storage;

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

/// The result of a host call that needs I/O, which arrives with a later update.
///
/// Keep the token in the node and call [`take`](Self::take) in each update until it returns
/// the result. The host wakes the node when the result arrives, so the node updates then even
/// if its inputs didn't change.
///
/// Dropping the token gives up on the result: the call still runs, but its result is thrown
/// away when it arrives.
#[must_use = "the call's result arrives through the token"]
pub struct Token<T> {
    id: u64,
    /// Whether `take` has returned the result.
    taken: bool,
    value: PhantomData<fn() -> T>,
}

impl<T: CallValue> Token<T> {
    /// The call's result, once it has arrived: its value, or why it failed. `None` until then,
    /// and again after the result was returned once.
    pub fn take(&mut self) -> Option<Result<T, HostError>> {
        if self.taken {
            return None;
        }
        let outcome = results::take(self.id)?;
        self.taken = true;
        Some(outcome.and_then(|bytes| {
            T::decode(&bytes).map_err(|error| HostError {
                kind: ErrorKind::Malformed,
                message: format!("couldn't decode the call's value: {error}"),
            })
        }))
    }
}

impl<T> Drop for Token<T> {
    fn drop(&mut self) {
        if !self.taken {
            results::abandon(self.id);
        }
    }
}

impl<T> fmt::Debug for Token<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("id", &self.id)
            .field("taken", &self.taken)
            .finish()
    }
}

/// Makes a call that needs I/O and returns the token its result will arrive through.
fn start<T>(request: &HostRequest<'_>) -> Result<Token<T>, HostError> {
    let request = request.encode().map_err(|_too_large| HostError {
        kind: ErrorKind::TooLarge,
        message: "the host call is longer than 4 GiB".into(),
    })?;
    let answer = send(&request)?;
    match HostResponse::decode(&answer) {
        Ok(HostResponse::Pending { id }) => {
            results::wait_for(id);
            Ok(Token {
                id,
                taken: false,
                value: PhantomData,
            })
        }
        Ok(HostResponse::Error(error)) => Err(error),
        Ok(HostResponse::Done) => Err(HostError {
            kind: ErrorKind::Malformed,
            message: "the host answered a call that needs I/O with Done".into(),
        }),
        Err(error) => Err(HostError {
            kind: ErrorKind::Malformed,
            message: format!("couldn't decode the host's answer: {error}"),
        }),
    }
}

/// Sends an encoded host call and returns the host's encoded answer.
#[cfg(target_arch = "wasm32")]
fn send(request: &[u8]) -> Result<Vec<u8>, HostError> {
    crate::export::call_host(request).ok_or_else(|| HostError {
        kind: ErrorKind::Failed,
        message: "the plugin had no memory left for the host call, or the host gave no answer"
            .into(),
    })
}

/// Natively there's no host to send the call to.
#[cfg(not(target_arch = "wasm32"))]
fn send(_request: &[u8]) -> Result<Vec<u8>, HostError> {
    Err(HostError {
        kind: ErrorKind::Failed,
        message: "there's no host when a plugin runs natively".into(),
    })
}

#[cfg(test)]
mod tests;
