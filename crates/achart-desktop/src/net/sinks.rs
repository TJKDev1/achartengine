//! Where [`Network`](super::Network) reports what happened. The host's types forward to
//! `achart-host`; only `HostServices` can make them, so the network's tests report to their
//! own.

use achart_abi::{HostError, HttpResponse, SocketMessage};
use achart_host::{Completion, ServerEvents, SocketEvents, StreamEnded};

/// Where a request's response goes: a `Completion` on the desktop.
pub(crate) trait CallSink {
    fn deliver(self, outcome: Result<HttpResponse, HostError>);
}

/// Where a WebSocket's events go: `SocketEvents` on the desktop.
pub(crate) trait SocketSink {
    fn on_open(&mut self, protocol: &str) -> Result<(), StreamEnded>;
    fn on_message(&mut self, message: SocketMessage<'_>) -> Result<(), StreamEnded>;
    fn on_close(self, code: u16, reason: &str);
    fn on_fail(self, error: HostError);
}

/// Where an event stream's response goes: `ServerEvents` on the desktop, which parses the
/// body into events.
pub(crate) trait EventSink {
    fn on_response(&mut self, status: u16, content_type: &str) -> Result<(), StreamEnded>;
    fn on_body(&mut self, bytes: &[u8]) -> Result<(), StreamEnded>;
    fn on_end(self);
    fn on_fail(self, error: HostError);
}

impl CallSink for Completion<HttpResponse> {
    fn deliver(self, outcome: Result<HttpResponse, HostError>) {
        self.finish(outcome);
    }
}

impl SocketSink for SocketEvents {
    fn on_open(&mut self, protocol: &str) -> Result<(), StreamEnded> {
        self.opened(protocol)
    }

    fn on_message(&mut self, message: SocketMessage<'_>) -> Result<(), StreamEnded> {
        self.message(message)
    }

    fn on_close(self, code: u16, reason: &str) {
        self.closed(code, reason);
    }

    fn on_fail(self, error: HostError) {
        self.fail(error);
    }
}

impl EventSink for ServerEvents {
    fn on_response(&mut self, status: u16, content_type: &str) -> Result<(), StreamEnded> {
        self.response(status, content_type)
    }

    fn on_body(&mut self, bytes: &[u8]) -> Result<(), StreamEnded> {
        self.body(bytes)
    }

    fn on_end(self) {
        self.ended();
    }

    fn on_fail(self, error: HostError) {
        self.fail(error);
    }
}
