//! WebSocket connections a plugin opens through the host, behind the `net` permission
//! (DESIGN §8, ADR 0024). The app's [`NetBackend`](crate::NetBackend) holds the sockets, and
//! reports what happens on each through its [`SocketEvents`].

use achart_abi::{ErrorKind, HostError, SocketEvent, SocketMessage};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::MAX_HTTP_RESPONSE_BYTES;
use crate::grants::GrantCheck;
use crate::link::Inbox;
use crate::net::{SOCKET_SCHEMES, Url, check_url, is_token_char, malformed};

/// How many bytes of messages the host holds for a node between two of its updates, over all
/// its connections: 16 MiB, as many as [`MAX_HTTP_RESPONSE_BYTES`], so a plugin with `net`
/// budgets the same memory for its feeds as for a response.
pub const MAX_UNREAD_SOCKET_BYTES: usize = MAX_HTTP_RESPONSE_BYTES;

/// How many events the host holds for a node between two of its updates, over all its
/// connections. 10,000 is 10 seconds of a feed that sends 1,000 trades a second, while an app
/// wakes a node whose results wait at its next frame, 16 ms later at 60 frames a second.
pub const MAX_UNREAD_SOCKET_EVENTS: usize = 10_000;

/// How many connections one node may hold open. A source usually needs one, since exchanges
/// send many symbols on one connection, and 8 leaves room for separate market-data and
/// account streams on a few exchanges. Each open socket holds a file descriptor and buffers in
/// the app.
pub const MAX_SOCKETS_PER_NODE: usize = 8;

/// A WebSocket connection the host has checked, for a [`NetBackend`](crate::NetBackend) to
/// open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketRequest {
    /// Where to connect: `wss`, or `ws` to localhost.
    pub url: Url,
    /// The subprotocols to offer, in the plugin's order of preference. Each is an HTTP token,
    /// and none appears twice.
    pub protocols: Vec<String>,
}

/// The number a [`NetBackend`](crate::NetBackend) gives a connection it opens, so the host can
/// name it when it sends a message or closes it. The backend chooses it, and must not give two
/// open connections the same one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SocketId(pub u64);

/// How a backend reports what happens on a connection. Each report reaches the node in its next
/// update.
///
/// Report [`opened`](Self::opened) once, then each message the server sends, then end the
/// stream with [`closed`](Self::closed) or [`fail`](Self::fail). The host fails the stream
/// itself if the backend reports a message before the connection opened, opens it twice, or
/// opens it with a subprotocol the plugin didn't offer.
///
/// [`opened`](Self::opened) and [`message`](Self::message) return [`StreamEnded`] once the host
/// has ended the stream: the plugin closed the connection, its node was removed, or it fell
/// behind (see [`MAX_UNREAD_SOCKET_BYTES`]). Close the socket then, and drop this.
///
/// Dropping it before the stream ended fails the stream with [`ErrorKind::Failed`], so a
/// plugin never waits on a connection the app forgot.
pub struct SocketEvents {
    id: u64,
    /// `None` once this has ended the stream, or a report found it ended.
    inbox: Option<Inbox>,
    /// The subprotocols the plugin offered, one of which the server may choose.
    offered: Vec<String>,
}

/// The host ended a connection's stream, so the backend should close the socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamEnded;

impl fmt::Display for StreamEnded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the host ended the connection's stream; close the socket")
    }
}

impl core::error::Error for StreamEnded {}

impl SocketEvents {
    /// The events of connect call `id`, which offered `offered`, and which `inbox` expects
    /// from now on.
    pub(crate) fn new(id: u64, inbox: Inbox, offered: Vec<String>) -> Self {
        inbox.open_stream(id);
        Self {
            id,
            inbox: Some(inbox),
            offered,
        }
    }

    /// Reports that the connection opened, with the subprotocol the server chose, `""` for
    /// none. One the plugin didn't offer fails the stream.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the host has ended the stream, or this ended it.
    pub fn opened(&mut self, protocol: &str) -> Result<(), StreamEnded> {
        if !protocol.is_empty() && !self.offered.iter().any(|offered| offered == protocol) {
            return self.report(Err(HostError {
                kind: ErrorKind::Failed,
                message: alloc::format!(
                    "the server chose the subprotocol {protocol:?}, which the plugin didn't offer"
                ),
            }));
        }
        self.report(Ok(SocketEvent::Opened {
            protocol: protocol.into(),
        }))
    }

    /// Reports a message the server sent.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the host has ended the stream.
    pub fn message(&mut self, message: SocketMessage<'_>) -> Result<(), StreamEnded> {
        self.report(Ok(match message {
            SocketMessage::Text(text) => SocketEvent::Text(text.into()),
            SocketMessage::Binary(bytes) => SocketEvent::Binary(bytes.into()),
        }))
    }

    /// Ends the stream: the server closed the connection with `code` and `reason`. Give 1005
    /// and `""` if its close frame had no code.
    pub fn closed(mut self, code: u16, reason: &str) {
        // The stream ends either way, so whether the host still wanted it doesn't matter.
        let _ended = self.report(Ok(SocketEvent::Closed {
            code,
            reason: reason.into(),
        }));
        self.inbox = None;
    }

    /// Ends the stream with `error`: the connection couldn't open, or broke. Use
    /// [`ErrorKind::Failed`] for a network or TLS error, and [`ErrorKind::TooLarge`] for a
    /// message past the backend's own limits.
    pub fn fail(mut self, error: HostError) {
        let _ended = self.report(Err(error));
    }

    /// Reports `event`, and forgets the inbox once the stream has ended, so `Drop` reports
    /// nothing more.
    pub(crate) fn report(
        &mut self,
        event: Result<SocketEvent, HostError>,
    ) -> Result<(), StreamEnded> {
        let inbox = self.inbox.as_ref().ok_or(StreamEnded)?;
        let delivered = inbox.push_event(self.id, event);
        if delivered.is_err() {
            self.inbox = None;
        }
        delivered
    }
}

impl Drop for SocketEvents {
    fn drop(&mut self) {
        let _ended = self.report(Err(HostError {
            kind: ErrorKind::Failed,
            message: "the app dropped the connection without ending it".into(),
        }));
    }
}

impl fmt::Debug for SocketEvents {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocketEvents")
            .field("id", &self.id)
            .field("ended", &self.inbox.is_none())
            .field("offered", &self.offered)
            .finish()
    }
}

/// The connection a plugin's connect call asks for, if `grants` allow it and its parts pass the
/// checks [`HostServices`](crate::HostServices) lists, or why the host refuses it. It doesn't
/// check the read licence, which the services hold.
pub(crate) fn check_connect(
    grants: GrantCheck<'_>,
    url: &str,
    protocols: &[&str],
) -> Result<SocketRequest, HostError> {
    let url = check_url(grants, url, SOCKET_SCHEMES)?;
    let mut seen = BTreeSet::new();
    for &protocol in protocols {
        if protocol.is_empty() || !protocol.chars().all(is_token_char) {
            return Err(malformed(alloc::format!(
                "{protocol:?} isn't a subprotocol: letters, digits and !#$%&'*+-.^_`|~"
            )));
        }
        if !seen.insert(protocol) {
            return Err(malformed(alloc::format!(
                "the subprotocol {protocol:?} is offered twice"
            )));
        }
    }
    Ok(SocketRequest {
        url,
        protocols: protocols.iter().map(|&protocol| protocol.into()).collect(),
    })
}

#[cfg(test)]
mod tests;
