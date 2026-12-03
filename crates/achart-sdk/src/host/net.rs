//! HTTP requests and WebSocket connections through the host, which need the `net`
//! permission for the URL's host (DESIGN §8, ADR 0022, ADR 0024).
//!
//! The host sends the request and returns the response with a later update, through the
//! [`Token`] each function returns. A response with any status, 404 or 500 included, is an
//! [`HttpResponse`]. The result fails when no response came, such as when the host couldn't
//! connect, with [`ErrorKind::Failed`].
//!
//! The host refuses the call with [`ErrorKind::Denied`], and the function returns the
//! [`HostError`], if:
//!
//! - the manifest's `net` list, as the user approved it, doesn't name the URL's host. List
//!   `api.example.com` for its default port, and `api.example.com:8443` for another, in lower
//!   case.
//! - the URL is `http://` to anywhere but `localhost`, `127.0.0.1` and `[::1]`. Use `https://`.
//! - the node has read rows whose licence forbids sending them outside the app. That lasts
//!   until the user replaces or restarts the node.
//!
//! It refuses the call with [`ErrorKind::Malformed`] if:
//!
//! - the URL isn't `https://` or `http://`, or holds a user name, a fragment (`#`), a space, a
//!   character outside ASCII, or a `%` that doesn't start an escape.
//! - the URL's host isn't ASCII letters, digits, `-` and `.`, or an IPv6 address in brackets,
//!   or its port isn't 1 to 65535.
//! - a header's name isn't an HTTP token, its value holds a line break or another control
//!   character, or it's one the host sets itself, such as `host` or `content-length`.
//! - a `GET` or `HEAD` has a body.
//!
//! The host follows no redirects: a 3xx response comes back as it is, and the plugin can send a
//! new request to its `location`, which the host checks again. The response body is at most
//! 16 MiB, and the plugin needs memory for it twice.
//!
//! A node that fetches a page of bars when it's built:
//!
//! ```
//! use achart_sdk::host::{HttpResponse, Token, net};
//!
//! struct Feed {
//!     page: Option<Token<HttpResponse>>,
//! }
//!
//! impl Feed {
//!     fn new() -> Self {
//!         let page = net::get("https://api.example.com/v1/bars?limit=500").ok();
//!         Self { page }
//!     }
//!
//!     /// Called at the start of each update.
//!     fn check_page(&mut self) -> Option<Vec<u8>> {
//!         let result = self.page.as_mut()?.take()?;
//!         self.page = None;
//!         match result {
//!             Ok(response) if response.status == 200 => Some(response.body),
//!             Ok(_) | Err(_) => None,
//!         }
//!     }
//! }
//! # let mut feed = Feed::new();
//! # assert_eq!(feed.check_page(), None);
//! ```
//!
//! # WebSocket connections
//!
//! [`connect`] opens a WebSocket to a `wss://` URL, or `ws://` to localhost, and returns a
//! [`Connection`]. The host refuses it for the reasons it refuses a request, and if a
//! subprotocol isn't an HTTP token, such as `v1` or `graphql-ws`, or is offered twice
//! (Malformed). The connection can't carry headers, since a browser can't send them, so
//! authenticate in the URL or in the first message.
//!
//! Each event reaches the node with a later update: first [`SocketEvent::Opened`], then each
//! message, until [`SocketEvent::Closed`] or a failure ends the connection. Read them with
//! [`Connection::next_event`] in each update. The plugin may send once its node has read
//! [`SocketEvent::Opened`].
//!
//! The host holds at most 10,000 events, or 16 MiB of messages, for a node between two of its
//! updates, over all its connections, and a connection whose event would pass that fails with
//! [`ErrorKind::TooLarge`]: connect again, and fetch what was missed over HTTP. The events an
//! update brings stay in the plugin's memory until it reads them, so read them all in each
//! update. A node may hold 8 connections open, and a connect past that fails with
//! [`ErrorKind::TooLarge`] too.
//!
//! A node that follows a trade feed:
//!
//! ```
//! use achart_sdk::host::{SocketEvent, net};
//!
//! struct Trades {
//!     feed: Option<net::Connection>,
//! }
//!
//! impl Trades {
//!     fn new() -> Self {
//!         let feed = net::connect("wss://stream.example.com/trades", &["v1"]).ok();
//!         Self { feed }
//!     }
//!
//!     /// Called in each update: the trades that arrived since the last.
//!     fn read_trades(&mut self) -> Vec<String> {
//!         let mut trades = Vec::new();
//!         let Some(feed) = self.feed.as_mut() else {
//!             return trades;
//!         };
//!         while let Some(event) = feed.next_event() {
//!             match event {
//!                 Ok(SocketEvent::Opened { .. }) => {
//!                     let _refused = feed.send_text(r#"{"subscribe":"BTC-USD"}"#);
//!                 }
//!                 Ok(SocketEvent::Text(trade)) => trades.push(trade),
//!                 Ok(SocketEvent::Binary(_) | SocketEvent::Closed { .. }) | Err(_) => {}
//!             }
//!         }
//!         if feed.has_ended() {
//!             self.feed = None;
//!         }
//!         trades
//!     }
//! }
//! # let mut trades = Trades::new();
//! # assert!(trades.read_trades().is_empty());
//! ```
//!
//! [`ErrorKind::Failed`]: super::ErrorKind::Failed
//! [`ErrorKind::Denied`]: super::ErrorKind::Denied
//! [`ErrorKind::Malformed`]: super::ErrorKind::Malformed
//! [`ErrorKind::TooLarge`]: super::ErrorKind::TooLarge

use core::fmt;

use achart_abi::{CallValue, HostRequest, SocketMessage};

use super::{
    HostError, HttpMethod, HttpResponse, SocketEvent, Token, abandon, finish, malformed, results,
    start, start_pending,
};

/// Sends a `GET` to `url` with no headers.
///
/// # Errors
///
/// Why the host refused the call.
pub fn get(url: &str) -> Result<Token<HttpResponse>, HostError> {
    request(HttpMethod::Get, url, &[], &[])
}

/// Sends a request with `headers`, as name and value, and `body`, empty for none.
///
/// # Errors
///
/// Why the host refused the call.
pub fn request(
    method: HttpMethod,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Token<HttpResponse>, HostError> {
    start(&HostRequest::Http {
        method,
        url,
        headers: headers.to_vec(),
        body,
    })
}

/// Opens a WebSocket to `url`, offering `protocols`, in order of preference, to the server.
///
/// # Errors
///
/// Why the host refused the call.
pub fn connect(url: &str, protocols: &[&str]) -> Result<Connection, HostError> {
    let request = HostRequest::Connect {
        url,
        protocols: protocols.to_vec(),
    };
    let id = start_pending(&request, results::Kind::Stream)?;
    Ok(Connection::waiting_for(id))
}

/// A WebSocket the plugin opened with [`connect`]. Keep it in the node and read its events with
/// [`next_event`](Self::next_event) in each update. The host wakes the node when events arrive.
///
/// Dropping it closes the connection, and the events still on their way are thrown away.
#[must_use = "the connection's events arrive through it, and dropping it closes it"]
pub struct Connection {
    id: u64,
    /// Whether [`next_event`](Self::next_event) has returned the connection's last event.
    ended: bool,
}

impl Connection {
    /// The connection of connect call `id`, which the host answered Pending.
    pub(super) fn waiting_for(id: u64) -> Self {
        Self { id, ended: false }
    }

    /// The oldest event that has arrived and hasn't been read, or `None` if there's none now.
    /// After [`SocketEvent::Closed`] or an error, it returns `None` for good.
    pub fn next_event(&mut self) -> Option<Result<SocketEvent, HostError>> {
        if self.ended {
            return None;
        }
        let event = results::take_event(self.id)?.and_then(|bytes| {
            SocketEvent::decode(&bytes)
                .map_err(|error| malformed(format!("couldn't decode the event: {error}")))
        });
        self.ended = event.as_ref().map_or(true, SocketEvent::ends_stream);
        Some(event)
    }

    /// Whether [`next_event`](Self::next_event) has returned the connection's last event.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.ended
    }

    /// Sends a text message, once [`SocketEvent::Opened`] has arrived.
    ///
    /// # Errors
    ///
    /// Why the host refused it: [`ErrorKind::Malformed`] before the connection opened,
    /// [`ErrorKind::Failed`] once it has ended, and [`ErrorKind::Denied`] while the node holds
    /// rows it may not send outside the app.
    ///
    /// [`ErrorKind::Malformed`]: super::ErrorKind::Malformed
    /// [`ErrorKind::Failed`]: super::ErrorKind::Failed
    /// [`ErrorKind::Denied`]: super::ErrorKind::Denied
    pub fn send_text(&self, text: &str) -> Result<(), HostError> {
        self.send(SocketMessage::Text(text))
    }

    /// Sends a binary message, once [`SocketEvent::Opened`] has arrived.
    ///
    /// # Errors
    ///
    /// As [`send_text`](Self::send_text).
    pub fn send_binary(&self, bytes: &[u8]) -> Result<(), HostError> {
        self.send(SocketMessage::Binary(bytes))
    }

    fn send(&self, message: SocketMessage<'_>) -> Result<(), HostError> {
        finish(&HostRequest::Send {
            id: self.id,
            message,
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        abandon(self.id, results::Kind::Stream);
    }
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("id", &self.id)
            .field("ended", &self.ended)
            .finish()
    }
}
