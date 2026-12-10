//! Calls to the host, as ordinary functions (ADR 0014).
//!
//! A plugin calls these while it answers the host, from its node's
//! [`update`](achart_core::Node::update) or the function that builds the node. The SDK
//! encodes the call, passes it to the host through the `achart::host_call` import, and reads
//! the answer, so a plugin never handles pointers or MessagePack.
//!
//! A call the host answers at once, such as [`log`], returns its answer. A call that needs I/O,
//! such as [`storage::get`] or [`net::get`], returns a [`Token`] at once, and its result
//! arrives with a later update, where the node takes it from the token (ADR 0021). A
//! WebSocket from [`net::connect`] is a [`net::Connection`], whose events arrive the same way
//! (ADR 0024), and so do those of an [`net::EventStream`] from [`net::event_stream`]
//! (ADR 0025), and so do a [`bus::Subscription`]'s messages from [`bus::subscribe`]
//! (ADR 0029). A call to another plugin's service from [`service::call`] returns a token whose
//! result is the answer, and the requests to a service the plugin serves arrive through a
//! [`service::Serving`] (ADR 0046). The commands the app runs arrive through a
//! [`command::Handling`] from [`command::handle`] (ADR 0052). There's no async: the node keeps the token, connection or
//! stream and checks it each update.
//!
//! There's no host when a plugin's tests run natively, so there [`log`] does nothing and the
//! calls that need I/O fail with [`ErrorKind::Failed`].

use core::cell::Cell;
use core::fmt;
use core::marker::PhantomData;

use achart_abi::manifest::Orders;
use achart_abi::{CallValue, HostRequest, HostResponse};

pub use achart_abi::{
    ErrorKind, HostError, HttpMethod, HttpResponse, KeyForm, LogLevel, MacAlgorithm, MessagePart,
    SecretPlace, SecretUse, Signature, SignatureEncoding, SocketEvent,
};

pub mod bus;
pub mod command;
pub mod net;
pub(crate) mod results;
pub mod service;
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

thread_local! {
    /// What Init said the plugin was granted.
    static GRANTED_ORDERS: Cell<Option<Orders>> = const { Cell::new(None) };
}

/// The orders the user granted this plugin, or `None` without the `orders` permission
/// (ADR 0031).
///
/// The host says in Init, before the function that builds the node runs, so a strategy built
/// only for live trading can refuse to start on paper:
///
/// ```
/// use achart_sdk::Orders;
/// use achart_sdk::host::orders;
///
/// fn check_live() -> Result<(), String> {
///     match orders() {
///         Some(Orders::Live) => Ok(()),
///         Some(Orders::Paper) | None => Err("this strategy only trades live".into()),
///     }
/// }
/// ```
#[must_use]
pub fn orders() -> Option<Orders> {
    GRANTED_ORDERS.with(Cell::get)
}

/// Keeps what Init said the plugin was granted, for [`orders`].
pub(crate) fn set_granted_orders(orders: Option<Orders>) {
    GRANTED_ORDERS.with(|granted| granted.set(orders));
}

/// The result of a host call that needs I/O, which arrives with a later update.
///
/// Keep the token in the node and call [`take`](Self::take) in each update until it returns
/// the result. The host wakes the node when the result arrives, so the node updates then even
/// if its inputs didn't change.
///
/// Dropping the token gives up on the result: the call still runs, but the host throws its
/// result away, so it doesn't wake the node. A node that only wants a call done, such as a set
/// it doesn't check, can drop the token at once.
#[must_use = "the call's result arrives through the token"]
pub struct Token<T> {
    id: u64,
    value: PhantomData<fn() -> T>,
}

impl<T: CallValue> Token<T> {
    /// The call's result, once it has arrived: its value, or why it failed. `None` until then,
    /// and again after the result was returned once.
    pub fn take(&mut self) -> Option<Result<T, HostError>> {
        let outcome = results::take(self.id)?;
        Some(outcome.and_then(|bytes| {
            T::decode(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the call's value: {error}")))
        }))
    }
}

impl<T> Drop for Token<T> {
    fn drop(&mut self) {
        // If the host can't be told to forget the call, its result still comes, and is thrown
        // away then.
        abandon(self.id, results::Kind::Once);
    }
}

impl<T> fmt::Debug for Token<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// Makes a call that needs I/O and returns the token its result will arrive through.
fn start<T>(request: &HostRequest<'_>) -> Result<Token<T>, HostError> {
    let id = start_pending(request, results::Kind::Once)?;
    Ok(Token {
        id,
        value: PhantomData,
    })
}

/// Makes a call that needs I/O, notes that its results of `kind` will come, and returns its id.
fn start_pending(request: &HostRequest<'_>, kind: results::Kind) -> Result<u64, HostError> {
    match ask(request)? {
        HostResponse::Pending { id } => {
            results::wait_for(id, kind);
            Ok(id)
        }
        HostResponse::Error(error) => Err(error),
        HostResponse::Done => Err(malformed(
            "the host answered a call that needs I/O with Done".into(),
        )),
    }
}

/// Makes a call the host answers at once, with Done or a refusal.
fn finish(request: &HostRequest<'_>) -> Result<(), HostError> {
    match ask(request)? {
        HostResponse::Done => Ok(()),
        HostResponse::Error(error) => Err(error),
        HostResponse::Pending { .. } => Err(malformed(
            "the host answered a call it should finish at once with Pending".into(),
        )),
    }
}

/// Encodes `request`, sends it to the host and decodes the answer.
fn ask(request: &HostRequest<'_>) -> Result<HostResponse, HostError> {
    let request = request.encode().map_err(|_too_large| HostError {
        kind: ErrorKind::TooLarge,
        message: "the host call is longer than 4 GiB".into(),
    })?;
    let answer = send(&request)?;
    HostResponse::decode(&answer)
        .map_err(|error| malformed(format!("couldn't decode the host's answer: {error}")))
}

/// Gives up on call `id`'s results: tells the host to forget the call, or, if it can't be
/// told, throws the results away as they arrive.
fn abandon(id: u64, kind: results::Kind) {
    if results::stop_waiting(id) && !forget(id) {
        results::throw_away(id, kind);
    }
}

/// Tells the host to throw away the result of call `id`. Returns whether it did.
fn forget(id: u64) -> bool {
    let Ok(request) = (HostRequest::Forget { id }).encode() else {
        return false;
    };
    send(&request).is_ok_and(|answer| HostResponse::decode(&answer) == Ok(HostResponse::Done))
}

fn malformed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Malformed,
        message,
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
