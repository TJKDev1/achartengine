//! Calls to the services other plugins provide, and serving those this plugin provides
//! (ADR 0046).
//!
//! The plugin declares both in `compute_plugin!` with `services = SERVICES`, and the host
//! refuses a call to a service it doesn't say it needs, or a serve of one it doesn't say it
//! provides, as [`ErrorKind::Denied`]. A request and an answer are MessagePack bytes in the
//! layout the service's contract defines.
//!
//! A call returns a [`Token`] whose result is the answer, which arrives after the step the
//! provider answers in. The host picks the provider when the call is made: the installed plugin
//! with the highest version the need's range takes. The call fails with [`ErrorKind::Failed`]
//! if no installed plugin meets the need, or if none of the provider's nodes serves the
//! service.
//!
//! A provider calls [`serve`] once, when its node is built, keeps the [`Serving`], and answers
//! the requests it brings in each update:
//!
//! ```
//! use achart_sdk::host::service::{self, Serving};
//!
//! struct Greeter {
//!     serving: Option<Serving>,
//! }
//!
//! impl Greeter {
//!     fn new() -> Self {
//!         // Natively there's no host, so the node runs without serving.
//!         Self { serving: service::serve("greeting").ok() }
//!     }
//!
//!     /// Called in each update.
//!     fn answer_requests(&mut self) {
//!         let Some(serving) = &mut self.serving else { return };
//!         while let Some(Ok(request)) = serving.next_request() {
//!             let greeting = [b"hello, ".as_slice(), &request.request].concat();
//!             // A refused answer, such as when the bus is full, may be sent again later.
//!             let _refused = service::respond(request.id, &greeting);
//!         }
//!     }
//! }
//! # Greeter::new().answer_requests();
//! ```
//!
//! [`ErrorKind::Denied`]: super::ErrorKind::Denied
//! [`ErrorKind::Failed`]: super::ErrorKind::Failed

pub use achart_abi::ServiceRequest;
use achart_abi::{CallValue, HostRequest};

use super::{HostError, Token, abandon, finish, malformed, results, start, start_pending};

/// Sends `request` to the provider of `service`. The token's result is the provider's answer.
///
/// # Errors
///
/// Why the host refused the call, such as [`ErrorKind::Denied`](super::ErrorKind::Denied) if
/// the plugin doesn't say it needs `service`, or
/// [`ErrorKind::Failed`](super::ErrorKind::Failed) if no installed plugin meets the need.
pub fn call(service: &str, request: &[u8]) -> Result<Token<Vec<u8>>, HostError> {
    start(&HostRequest::CallService { service, request })
}

/// Starts serving `service`. Keep the [`Serving`] in the node and answer its requests in each
/// update; dropping it stops serving, and fails the requests it brought that weren't answered.
///
/// # Errors
///
/// Why the host refused the call, such as [`ErrorKind::Denied`](super::ErrorKind::Denied) if
/// the plugin doesn't say it provides `service`.
pub fn serve(service: &str) -> Result<Serving, HostError> {
    let id = start_pending(&HostRequest::Serve { service }, results::Kind::Subscription)?;
    Ok(Serving::waiting_for(id))
}

/// Answers the request that arrived with id `request`.
///
/// # Errors
///
/// Why the host refused the answer: [`ErrorKind::Malformed`](super::ErrorKind::Malformed) if no
/// request with that id waits for one, or [`ErrorKind::TooLarge`](super::ErrorKind::TooLarge)
/// if the bus is full until its next delivery, after which the answer may be sent again.
pub fn respond(request: u64, response: &[u8]) -> Result<(), HostError> {
    finish(&HostRequest::Respond { request, response })
}

/// The requests other plugins send to a service the plugin serves, from [`serve`].
#[must_use = "the requests arrive through it, and dropping it stops serving"]
#[derive(Debug)]
pub struct Serving {
    id: u64,
    /// Whether [`next_request`](Self::next_request) has returned the failure that ended it.
    ended: bool,
}

impl Serving {
    /// The serving of serve call `id`, which the host answered Pending.
    pub(super) fn waiting_for(id: u64) -> Self {
        Self { id, ended: false }
    }

    /// The oldest request that has arrived and hasn't been read, or `None` if there's none
    /// now. A failure, such as [`ErrorKind::TooLarge`](super::ErrorKind::TooLarge) when the
    /// node fell behind, ends the serving, and it returns `None` for good after it.
    pub fn next_request(&mut self) -> Option<Result<ServiceRequest, HostError>> {
        if self.ended {
            return None;
        }
        let request = results::take_event(self.id)?.and_then(|bytes| {
            ServiceRequest::decode(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the request: {error}")))
        });
        if request.is_err() {
            self.ended = true;
            // A request that doesn't decode ends the serving here, so stop the host sending
            // more. After the host's own failure this does nothing.
            abandon(self.id, results::Kind::Subscription);
        }
        Some(request)
    }

    /// Whether a failure has ended the serving.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.ended
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        abandon(self.id, results::Kind::Subscription);
    }
}
