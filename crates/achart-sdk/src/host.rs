//! Calls to the host, as ordinary functions (ADR 0014).
//!
//! A plugin calls these while it answers the host, from its node's
//! [`update`](achart_core::Node::update) or the function that builds the node. The SDK
//! encodes the call, passes it to the host through the `achart::host_call` import, and reads
//! the answer, so a plugin never handles pointers or MessagePack.
//!
//! A call the host answers at once, such as [`log`], returns its answer. A call that needs I/O,
//! such as [`storage::get`] or [`net::get`], returns a [`Token`] at once, and its result arrives
//! with a later update, where the node takes it from the token (ADR 0021). A WebSocket from
//! [`net::connect`] is a [`net::Connection`], whose events arrive the same way (ADR 0024), and so
//! do those of an [`net::EventStream`] from [`net::event_stream`] (ADR 0025), and so do a
//! [`bus::Subscription`]'s messages from [`bus::subscribe`] (ADR 0029). A call to another plugin's
//! service from [`service::call`] returns a token whose result is the answer, and the requests to a
//! service the plugin serves arrive through a [`service::Serving`] (ADR 0046). The commands the app
//! runs arrive through a [`command::Handling`] from [`command::handle`] (ADR 0052). A panel
//! requests an order in the user's name with [`order::request_order`], and its news arrive through
//! an [`order::OrderCall`] (ADR 0105). A shell changes the app with the calls of [`shell`], which
//! the host answers at once (ADR 0064). There's no async: the node keeps the token, connection or
//! stream and checks it each update.
//!
//! There's no host when a plugin's tests run natively, so there [`log`] does nothing and the
//! calls that need I/O fail with [`ErrorKind::Failed`].

use core::cell::Cell;
#[cfg(not(target_arch = "wasm32"))]
use core::cell::RefCell;
use core::fmt;
use core::marker::PhantomData;

use achart_abi::manifest::Orders;
use achart_abi::{CallValue, HostRequest, HostResponse};
use achart_draw::text::{Measure, Metrics, Run};

pub use achart_abi::{
    ErrorKind, HostError, HttpMethod, HttpResponse, KeyForm, LogLevel, MacAlgorithm, MessagePart,
    SecretPlace, SecretUse, Signature, SignatureEncoding, SocketEvent,
};

pub mod bus;
pub mod command;
pub mod net;
pub mod order;
pub(crate) mod results;
pub mod service;
pub mod shell;
pub mod source;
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

/// Measures `run` as the host's frontend draws it, for a panel's layout, its carets and
/// hit-testing in its text (ADR 0063). It needs no permission.
///
/// The host answers during a panel's Theme, View, Input and App data, and refuses the call as
/// [`ErrorKind::Denied`] in a node's update or while it builds, so a node's outputs can't depend
/// on the fonts of the machine. A panel usually measures through [`Measurer`] instead.
///
/// # Errors
///
/// The host's refusal, or [`ErrorKind::Malformed`] for an answer that doesn't decode.
pub fn measure_text(run: &Run<'_>) -> Result<Metrics, HostError> {
    value(&HostRequest::MeasureText(run.clone()))
}

/// Puts `text` on the system clipboard, for a copy or a cut in a panel's text field
/// (ADR 0009). It needs the `clipboard` permission.
///
/// The host takes the call only while the panel handles an Input, so text reaches the clipboard
/// only when the user acted. A panel built with `achart-ui` passes on what a copy or a cut took:
///
/// ```
/// # struct Response { copied: Option<String> }
/// # let response = Response { copied: Some("BTCUSD".into()) };
/// use achart_sdk::host::write_clipboard;
///
/// if let Some(text) = &response.copied {
///     // On a refusal the clipboard keeps what it held, and a cut has already removed the text.
///     let _copied = write_clipboard(text);
/// }
/// ```
///
/// A paste needs no call: on the platform's paste chord in a panel's text field, the host reads
/// the clipboard and sends its text as a commit, as if typed.
///
/// # Errors
///
/// The host's refusal: [`ErrorKind::Denied`] without the permission, outside an Input, or while
/// the rows the node has read forbid export, and [`ErrorKind::Failed`] if the platform's
/// clipboard couldn't be written.
pub fn write_clipboard(text: &str) -> Result<(), HostError> {
    finish(&HostRequest::WriteClipboard { text })
}

/// Measures text through the host, with [`measure_text`], so a panel and `achart-ui` lay out
/// the same in a plugin as in a native host (ADR 0063). A run the host doesn't measure, such
/// as one measured outside a panel's messages, or natively, where there's no host, gives
/// `Metrics::default()`, as [`Metrics`] says for a run that can't be measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measurer;

impl Measure for Measurer {
    fn measure(&self, run: &Run<'_>) -> Metrics {
        within(measure_text(run).unwrap_or_default(), run.content.len())
    }
}

/// `metrics` without the boundaries past `len` bytes. A host's measurer is trusted, but an
/// offset past the run would make a caret slice outside its text.
fn within(mut metrics: Metrics, len: usize) -> Metrics {
    metrics.boundaries.retain(|boundary| boundary.offset <= len);
    metrics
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
/// it doesn't check, can drop the token at once. A claim is the exception: one whose token is
/// dropped before its result takes no name ([`storage::claim`]).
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
pub(crate) fn start_pending(
    request: &HostRequest<'_>,
    kind: results::Kind,
) -> Result<u64, HostError> {
    match ask(request)? {
        HostResponse::Pending { id } => {
            results::wait_for(id, kind);
            Ok(id)
        }
        HostResponse::Error(error) => Err(error),
        HostResponse::Done => Err(malformed(
            "the host answered a call that needs I/O with Done".into(),
        )),
        HostResponse::Value(_) => Err(malformed(
            "the host answered a call that needs I/O with a value".into(),
        )),
    }
}

/// Makes a call the host answers at once, with Done or a refusal.
pub(crate) fn finish(request: &HostRequest<'_>) -> Result<(), HostError> {
    match ask(request)? {
        HostResponse::Done => Ok(()),
        HostResponse::Error(error) => Err(error),
        HostResponse::Pending { .. } => Err(malformed(
            "the host answered a call it should finish at once with Pending".into(),
        )),
        HostResponse::Value(_) => Err(malformed(
            "the host answered a call it should finish with a value".into(),
        )),
    }
}

/// Makes a call the host answers at once with a value of type `T`, or a refusal.
fn value<T: CallValue>(request: &HostRequest<'_>) -> Result<T, HostError> {
    match ask(request)? {
        HostResponse::Value(bytes) => T::decode(&bytes)
            .map_err(|error| malformed(format!("couldn't decode the call's value: {error}"))),
        HostResponse::Error(error) => Err(error),
        HostResponse::Done | HostResponse::Pending { .. } => Err(malformed(
            "the host answered a call for a value without one".into(),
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
pub(crate) fn abandon(id: u64, kind: results::Kind) {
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

pub(crate) fn malformed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Malformed,
        message,
    }
}

#[cfg(not(target_arch = "wasm32"))]
type NativeHandler = Box<dyn FnMut(&[u8]) -> Result<Vec<u8>, HostError>>;

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    /// Active native test host for this thread while a harness call is running.
    static NATIVE_HOST: RefCell<Option<NativeHandler>> = const { RefCell::new(None) };
}

#[cfg(not(target_arch = "wasm32"))]
struct RestoreNativeHost(Option<NativeHandler>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for RestoreNativeHost {
    fn drop(&mut self) {
        NATIVE_HOST.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}

/// Runs `run` with `handler` answering host calls on this thread, restoring any previous handler
/// when `run` returns or unwinds.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn with_native_host<R>(
    handler: impl FnMut(&[u8]) -> Result<Vec<u8>, HostError> + 'static,
    run: impl FnOnce() -> R,
) -> R {
    let previous = NATIVE_HOST.with(|slot| slot.borrow_mut().replace(Box::new(handler)));
    let _restore = RestoreNativeHost(previous);
    run()
}

#[cfg(target_arch = "wasm32")]
use crate::export::call_host as send;

/// Natively there's no host to send the call to unless a test harness installed one.
#[cfg(not(target_arch = "wasm32"))]
fn send(request: &[u8]) -> Result<Vec<u8>, HostError> {
    let mut active = RestoreNativeHost(NATIVE_HOST.with(|slot| slot.borrow_mut().take()));
    let Some(handler) = active.0.as_mut() else {
        return Err(HostError {
            kind: ErrorKind::Failed,
            message: "there's no host when a plugin runs natively".into(),
        });
    };
    handler(request)
}

#[cfg(test)]
mod tests;
