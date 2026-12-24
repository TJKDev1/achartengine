//! HTTP requests, WebSocket connections and server-sent events through the host, which need
//! the `net` permission for the URL's host (DESIGN §8, ADR 0022, ADR 0024, ADR 0025), and the
//! secrets that authenticate them (ADR 0026).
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
//!                 Ok(
//!                     SocketEvent::Binary(_)
//!                     | SocketEvent::Closed { .. }
//!                     | SocketEvent::ServerEvent { .. },
//!                 )
//!                 | Err(_) => {}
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
//! # Server-sent events
//!
//! [`event_stream`] sends a `GET` with `headers` to an `https://` URL, or `http://` to
//! localhost, and follows the stream of server-sent events it answers with. It returns an
//! [`EventStream`]. The host refuses it for the reasons it refuses a request, and if it sets
//! the `accept` header, which the host sets to `text/event-stream` (Malformed).
//!
//! Each event reaches the node with a later update, as a connection's do: first
//! [`SocketEvent::Opened`], then a [`SocketEvent::ServerEvent`] for each event, until
//! [`SocketEvent::Closed`] or a failure ends the stream. The stream fails with
//! [`ErrorKind::Failed`] if the response's status isn't 200 or its content type isn't
//! `text/event-stream`. The host doesn't connect again: to resume, call [`event_stream`] again
//! with a `last-event-id` header holding the last event's id. Each event's id is the last one
//! the server set, or else the `last-event-id` the stream sent, so it's always the place to
//! resume from. Event streams count against the limits of connections, and a node may hold 8
//! of the two together.
//!
//! A node that connects again at once after every failure can spin: a 401 fails each new
//! stream as soon as it opens. Connect again after [`SocketEvent::Closed`], and after a failure
//! only once some time has passed.
//!
//! A node that follows a stream of quotes:
//!
//! ```
//! use achart_sdk::host::{SocketEvent, net};
//!
//! struct Quotes {
//!     feed: Option<net::EventStream>,
//!     /// The id of the last event read, to resume from.
//!     last_id: String,
//! }
//!
//! impl Quotes {
//!     /// Follows the stream, from the event after `last_id` if it isn't empty.
//!     fn follow(last_id: String) -> Self {
//!         let url = "https://stream.example.com/quotes";
//!         let mut headers = vec![("authorization", "Bearer token")];
//!         if !last_id.is_empty() {
//!             headers.push(("last-event-id", last_id.as_str()));
//!         }
//!         let feed = net::event_stream(url, &headers).ok();
//!         Self { feed, last_id }
//!     }
//!
//!     /// Called in each update: the quotes that arrived since the last.
//!     fn read_quotes(&mut self) -> Vec<String> {
//!         let mut quotes = Vec::new();
//!         let Some(feed) = self.feed.as_mut() else {
//!             return quotes;
//!         };
//!         let mut closed = false;
//!         while let Some(event) = feed.next_event() {
//!             match event {
//!                 Ok(SocketEvent::ServerEvent { event, data, id }) => {
//!                     if event == "quote" {
//!                         quotes.push(data);
//!                     }
//!                     self.last_id = id;
//!                 }
//!                 Ok(SocketEvent::Closed { .. }) => closed = true,
//!                 Ok(SocketEvent::Opened { .. } | SocketEvent::Text(_) | SocketEvent::Binary(_))
//!                 | Err(_) => {}
//!             }
//!         }
//!         if closed {
//!             // The server ended the response, so resume after the last event read.
//!             let last_id = core::mem::take(&mut self.last_id);
//!             *self = Self::follow(last_id);
//!         } else if feed.has_ended() {
//!             // It failed: stay down rather than retry at once.
//!             self.feed = None;
//!         }
//!         quotes
//!     }
//! }
//! # let mut quotes = Quotes::follow(String::new());
//! # assert!(quotes.read_quotes().is_empty());
//! ```
//!
//! # Secrets
//!
//! A plugin with the `secrets` permission authenticates its calls with the user's secrets
//! without seeing them (ADR 0026). [`request_with_secrets`], [`event_stream_with_secrets`],
//! [`connect_with_secrets`] and [`Connection::send_text_with_secrets`] take a list of
//! [`SecretUse`]s. [`SecretUse::Insert`] puts a token, such as an API key, in a header, a query
//! parameter or in place of a marker in the body. [`SecretUse::Sign`] signs a message with an
//! HMAC under a signing key, and puts the signature there. The plugin never sees the token or
//! the signature.
//!
//! The user enters each secret for the hosts it may go to, as a token or a signing key. The
//! host refuses the call with [`ErrorKind::Denied`] if the manifest's `secrets` list, as the
//! user approved it, doesn't name a secret, if the call's host isn't one of the secret's, or if
//! a use inserts a signing key or signs with a token. It refuses it with
//! [`ErrorKind::Malformed`] if a use's place is one the call lacks, it sets a header twice, or
//! a marker doesn't occur in the body exactly once, and with [`ErrorKind::Failed`] if the user
//! hasn't set the secret. A token replaces its marker as it is, without escaping.
//!
//! A request to an exchange that wants the API key in a header and an HMAC-SHA256 of the query
//! in hex as its last parameter:
//!
//! ```
//! use achart_sdk::host::{
//!     HttpMethod, KeyForm, MacAlgorithm, MessagePart, SecretPlace, SecretUse, Signature,
//!     SignatureEncoding, net,
//! };
//!
//! let query = "symbol=BTCUSDT&timestamp=1700000000000";
//! let url = format!("https://api.example.com/v3/account?{query}");
//! let secrets = [
//!     SecretUse::Insert {
//!         secret: "example-api-key",
//!         place: SecretPlace::Header("x-api-key"),
//!     },
//!     SecretUse::Sign(Signature {
//!         key: "example-api-secret",
//!         key_form: KeyForm::Utf8,
//!         algorithm: MacAlgorithm::HmacSha256,
//!         message: vec![MessagePart::Bytes(query.as_bytes())],
//!         encoding: SignatureEncoding::LowerHex,
//!         place: SecretPlace::Query("signature"),
//!     }),
//! ];
//! let account = net::request_with_secrets(HttpMethod::Get, &url, &[], &[], &secrets);
//! # assert!(account.is_err());
//! ```
//!
//! [`ErrorKind::Failed`]: super::ErrorKind::Failed
//! [`ErrorKind::Denied`]: super::ErrorKind::Denied
//! [`ErrorKind::Malformed`]: super::ErrorKind::Malformed
//! [`ErrorKind::TooLarge`]: super::ErrorKind::TooLarge

use core::fmt;

use achart_abi::{CallValue, HostRequest, SocketMessage};

use super::{
    HostError, HttpMethod, HttpResponse, SecretUse, SocketEvent, Token, abandon, finish, malformed,
    results, start, start_pending,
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
    request_with_secrets(method, url, headers, body, &[])
}

/// Sends a request as [`request`] does, with `secrets` in its headers, query or body.
///
/// # Errors
///
/// Why the host refused the call.
pub fn request_with_secrets(
    method: HttpMethod,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    secrets: &[SecretUse<'_>],
) -> Result<Token<HttpResponse>, HostError> {
    start(&HostRequest::Http {
        method,
        url,
        headers: headers.to_vec(),
        body,
        secrets: secrets.to_vec(),
    })
}

/// Opens a WebSocket to `url`, offering `protocols`, in order of preference, to the server.
///
/// # Errors
///
/// Why the host refused the call.
pub fn connect(url: &str, protocols: &[&str]) -> Result<Connection, HostError> {
    connect_with_secrets(url, protocols, &[])
}

/// Opens a WebSocket as [`connect`] does, with `secrets` in the URL's query.
///
/// # Errors
///
/// Why the host refused the call.
pub fn connect_with_secrets(
    url: &str,
    protocols: &[&str],
    secrets: &[SecretUse<'_>],
) -> Result<Connection, HostError> {
    let request = HostRequest::Connect {
        url,
        protocols: protocols.to_vec(),
        secrets: secrets.to_vec(),
    };
    let id = start_pending(&request, EVENTS)?;
    Ok(Connection::waiting_for(id))
}

/// Sends a `GET` with `headers`, as name and value, to `url`, and follows the server-sent
/// events it answers with.
///
/// # Errors
///
/// Why the host refused the call.
pub fn event_stream(url: &str, headers: &[(&str, &str)]) -> Result<EventStream, HostError> {
    event_stream_with_secrets(url, headers, &[])
}

/// Follows a stream of server-sent events as [`event_stream`] does, with `secrets` in the
/// request's headers or query.
///
/// # Errors
///
/// Why the host refused the call.
pub fn event_stream_with_secrets(
    url: &str,
    headers: &[(&str, &str)],
    secrets: &[SecretUse<'_>],
) -> Result<EventStream, HostError> {
    let request = HostRequest::EventStream {
        url,
        headers: headers.to_vec(),
        secrets: secrets.to_vec(),
    };
    let id = start_pending(&request, EVENTS)?;
    Ok(EventStream::waiting_for(id))
}

/// A connection's or event stream's events, which a failure or a Closed event ends. Each is decoded
/// here as it arrives, and again when the plugin reads it.
pub(super) const EVENTS: results::Kind = results::Kind::Stream(|outcome| {
    outcome.as_ref().map_or(true, |bytes| {
        SocketEvent::decode(bytes).is_ok_and(|event| event.ends_stream())
    })
});

/// A WebSocket the plugin opened with [`connect`]. Keep it in the node and read its events with
/// [`next_event`](Self::next_event) in each update. The host wakes the node when events arrive.
///
/// Dropping it closes the connection, and the events still on their way are thrown away.
#[must_use = "the connection's events arrive through it, and dropping it closes it"]
pub struct Connection {
    events: Events,
}

/// A stream of server-sent events the plugin follows with [`event_stream`]. It works as a
/// [`Connection`] does, without sends: keep it in the node, read its events in each update, and
/// drop it to close the stream.
#[must_use = "the stream's events arrive through it, and dropping it closes it"]
pub struct EventStream {
    events: Events,
}

/// The events of a connection or event stream.
struct Events {
    id: u64,
    /// Whether [`next`](Self::next) has returned the last event.
    ended: bool,
}

impl Events {
    /// The events of call `id`, which the host answered Pending.
    fn waiting_for(id: u64) -> Self {
        Self { id, ended: false }
    }

    fn next(&mut self) -> Option<Result<SocketEvent, HostError>> {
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
}

impl Drop for Events {
    fn drop(&mut self) {
        abandon(self.id, EVENTS);
    }
}

impl EventStream {
    /// The stream of event stream call `id`, which the host answered Pending.
    pub(super) fn waiting_for(id: u64) -> Self {
        Self {
            events: Events::waiting_for(id),
        }
    }

    /// The oldest event that has arrived and hasn't been read, or `None` if there's none now.
    /// After [`SocketEvent::Closed`] or an error, it returns `None` for good.
    pub fn next_event(&mut self) -> Option<Result<SocketEvent, HostError>> {
        self.events.next()
    }

    /// Whether [`next_event`](Self::next_event) has returned the stream's last event.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.events.ended
    }
}

impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("id", &self.events.id)
            .field("ended", &self.events.ended)
            .finish()
    }
}

impl Connection {
    /// The connection of connect call `id`, which the host answered Pending.
    pub(super) fn waiting_for(id: u64) -> Self {
        Self {
            events: Events::waiting_for(id),
        }
    }

    /// The oldest event that has arrived and hasn't been read, or `None` if there's none now.
    /// After [`SocketEvent::Closed`] or an error, it returns `None` for good.
    pub fn next_event(&mut self) -> Option<Result<SocketEvent, HostError>> {
        self.events.next()
    }

    /// Whether [`next_event`](Self::next_event) has returned the connection's last event.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.events.ended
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
        self.send(SocketMessage::Text(text), &[])
    }

    /// Sends a binary message, once [`SocketEvent::Opened`] has arrived.
    ///
    /// # Errors
    ///
    /// As [`send_text`](Self::send_text).
    pub fn send_binary(&self, bytes: &[u8]) -> Result<(), HostError> {
        self.send(SocketMessage::Binary(bytes), &[])
    }

    /// Sends a text message as [`send_text`](Self::send_text) does, with `secrets` in place of
    /// markers in `text`, such as a login holding an API key and a signature.
    ///
    /// # Errors
    ///
    /// As [`send_text`](Self::send_text), and the refusals of secrets in the module's docs.
    pub fn send_text_with_secrets(
        &self,
        text: &str,
        secrets: &[SecretUse<'_>],
    ) -> Result<(), HostError> {
        self.send(SocketMessage::Text(text), secrets)
    }

    /// Sends a binary message with `secrets` in place of markers in `bytes`.
    ///
    /// # Errors
    ///
    /// As [`send_text_with_secrets`](Self::send_text_with_secrets).
    pub fn send_binary_with_secrets(
        &self,
        bytes: &[u8],
        secrets: &[SecretUse<'_>],
    ) -> Result<(), HostError> {
        self.send(SocketMessage::Binary(bytes), secrets)
    }

    fn send(&self, message: SocketMessage<'_>, secrets: &[SecretUse<'_>]) -> Result<(), HostError> {
        finish(&HostRequest::Send {
            id: self.events.id,
            message,
            secrets: secrets.to_vec(),
        })
    }
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("id", &self.events.id)
            .field("ended", &self.events.ended)
            .finish()
    }
}
