//! Network access for plugins, behind the `net` permission (DESIGN §8, ADR 0022, ADR 0024,
//! ADR 0025): the [`NetBackend`] the app implements, the checked [`Url`], and the checks every
//! HTTP request, WebSocket connection and event stream passes, which
//! [`HostServices`](crate::HostServices) lists for the app.

use achart_abi::manifest::Permission;
use achart_abi::{ErrorKind, HostError, HttpMethod, HttpResponse, SocketMessage};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::grants::GrantCheck;
use crate::{Completion, ServerEvents, SocketEvents, SocketId, SocketRequest};

/// The longest response body a [`NetBackend`] may deliver, in bytes. 16 MiB holds about
/// 150,000 bars as JSON at about 110 bytes a bar, far more than the 1,000 to 5,000 bars that
/// exchange APIs return per page.
///
/// The body reaches the plugin inside an Update, and the plugin decodes a copy of it, so a
/// plugin with `net` needs memory for the body twice: give it 32 MiB more than it needs
/// otherwise. A plugin out of memory fails its update, and the response is lost.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Where the app sends plugins' HTTP requests and opens their WebSocket connections and event
/// streams. The desktop app uses an HTTP client, and a browser `fetch` and `WebSocket`.
///
/// # HTTP requests
///
/// [`HostServices`](crate::HostServices) checks each request against the plugin's grants, then
/// hands it to the backend with the plugin's id. A backend may finish the request's
/// [`Completion`] before `request` returns, or later, once the response has come. It sends the
/// request as it is.
///
/// It must:
///
/// - **follow no redirects.** A redirect may lead to a host the plugin wasn't granted, so the
///   plugin gets the 3xx response and sends a new request, which the host checks again.
/// - **keep nothing between requests** that one plugin could read through another: no cookie
///   jar, no credentials of its own, and no cache shared between plugins.
/// - **give up after a timeout** of its choosing, and fail the call with
///   [`ErrorKind::Failed`]. The host has no clock (DESIGN §7).
/// - **stop reading a body past [`MAX_HTTP_RESPONSE_BYTES`]** and fail the call with
///   [`ErrorKind::TooLarge`].
/// - **give header names in lower case**, grouped by name, each name's values in the order the
///   server sent them, and decode each value as UTF-8, with U+FFFD for the bytes that aren't.
/// - **fail a status outside 100 to 599** with [`ErrorKind::Failed`]. A plugin can't decode
///   one.
///
/// It fails the call with [`ErrorKind::Failed`] when no response came, such as when the host
/// can't be reached or TLS fails. Any other response, 404 or 500 included, is the call's value.
/// A failure's message reaches the plugin, after the host replaces each secret it put into the
/// call with `<secret>` (ADR 0026), so it may quote the URL.
///
/// # WebSocket connections
///
/// The services check a connection as they check a request, then hand it to
/// [`connect`](Self::connect) with the [`SocketEvents`] that the backend reports through. The
/// backend opens the socket, offering the request's subprotocols and sending no headers of the
/// plugin's, since a browser can't. It must:
///
/// - **follow no redirects** in the handshake, and keep no cookies or credentials, as for
///   requests.
/// - **close the socket once a report returns [`StreamEnded`](crate::StreamEnded)**, or once
///   [`close`](Self::close) names it.
/// - **keep its own limit on the messages it queues to send**, and fail the stream with
///   [`ErrorKind::TooLarge`] past it.
///
/// The host has no clock, so pings, pongs and timeouts are the backend's. The host fails a
/// stream whose server chose a subprotocol the plugin didn't offer, so the backend needn't.
///
/// # Event streams
///
/// The services check an event stream as they check a `GET` request, then hand it to
/// [`open_event_stream`](Self::open_event_stream) with the [`ServerEvents`] that the backend
/// reports through. The backend sends the request with the plugin's headers and an `accept`
/// header of [`EVENT_STREAM_TYPE`](crate::EVENT_STREAM_TYPE), and reports the response's status
/// and content type. It then passes on the body's bytes as they come, after undoing any
/// transfer or content encoding, and the host parses them into events. A browser backend uses
/// `fetch` with a streamed body, since `EventSource` can't send headers.
///
/// The rules for requests hold, except that the backend reads the body for as long as the stream lasts, with no limit
/// on its length, and closes the connection once a report returns
/// [`StreamEnded`](crate::StreamEnded) or [`close`](Self::close) names it.
///
/// The app must not hold the backend borrowed while it removes or restarts nodes: the host
/// then can't call [`close`](Self::close), and the backend learns that the stream ended only
/// when it next reports on that connection or event stream.
pub trait NetBackend {
    /// Sends `request` for the plugin with id `plugin`. Finish `done` with the response.
    fn request(&mut self, plugin: &str, request: HttpRequest, done: Completion<HttpResponse>);

    /// Opens the connection `request` asks for, for the plugin with id `plugin`, and returns
    /// the number that [`send`](Self::send) and [`close`](Self::close) name it by. Report what
    /// happens on it through `events`, at once or later.
    fn connect(&mut self, plugin: &str, request: SocketRequest, events: SocketEvents) -> SocketId;

    /// Sends `message` on connection `socket`, which has opened and whose stream hasn't ended.
    fn send(&mut self, socket: SocketId, message: SocketMessage<'_>);

    /// Sends the event stream's `request`, a `GET`, for the plugin with id `plugin`, and
    /// returns the number that [`close`](Self::close) names it by. Connections and event
    /// streams share these numbers. Report the response through `events`, at once or later.
    fn open_event_stream(
        &mut self,
        plugin: &str,
        request: HttpRequest,
        events: ServerEvents,
    ) -> SocketId;

    /// Closes connection or event stream `socket`, because the plugin closed it or its node
    /// went away. A WebSocket closes with code 1000. Report nothing more on it.
    fn close(&mut self, socket: SocketId);
}

/// An HTTP request the host has checked, for a [`NetBackend`] to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// The method.
    pub method: HttpMethod,
    /// Where to send it.
    pub url: Url,
    /// The headers, as name and value, in the plugin's order. None is one the backend sets
    /// itself, such as `host` or `content-length` (see [`RESERVED_HEADERS`]).
    pub headers: Vec<(String, String)>,
    /// The body, empty for none. Always empty for `GET` and `HEAD`.
    pub body: Vec<u8>,
}

/// The headers a plugin may not set, in lower case, because the backend sets them from the URL
/// and the body, or because they control the connection rather than the request. A plugin that
/// set `host` could reach a server other than the one its grant names. One that set
/// `accept-encoding` would get the body compressed, since a backend undoes only the encodings it
/// asked for itself, and a browser sets it too.
pub const RESERVED_HEADERS: [&str; 12] = [
    "accept-encoding",
    "connection",
    "content-length",
    "expect",
    "host",
    "keep-alive",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// A URL the host parsed and checked, for an HTTP request or a WebSocket connection. The host
/// accepts only URLs that every parser reads the same way, so the backend connects to the host
/// the check saw.
///
/// `Display` gives the URL to send, without the default port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    scheme: Scheme,
    /// A name in lower case, `localhost` or an IPv6 address in brackets.
    host: String,
    port: u16,
    /// The path and query, starting with `/`, in characters RFC 3986 allows.
    target: String,
}

/// The scheme of a [`Url`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scheme {
    /// `http`, which only reaches localhost.
    Http,
    /// `https`.
    Https,
    /// `ws`, a WebSocket without TLS, which only reaches localhost.
    Ws,
    /// `wss`, a WebSocket over TLS.
    Wss,
}

impl Scheme {
    /// The scheme's name, as a URL spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Ws => "ws",
            Self::Wss => "wss",
        }
    }

    /// The port a URL with this scheme reaches when it names none.
    #[must_use]
    pub fn default_port(self) -> u16 {
        match self {
            Self::Http | Self::Ws => 80,
            Self::Https | Self::Wss => 443,
        }
    }

    /// Whether the scheme runs over TLS. One that doesn't may only reach localhost.
    #[must_use]
    pub fn is_secure(self) -> bool {
        match self {
            Self::Https | Self::Wss => true,
            Self::Http | Self::Ws => false,
        }
    }
}

/// The two schemes a kind of call may use: one over TLS, and one that may only reach
/// localhost.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SchemePair {
    pub(crate) secure: Scheme,
    pub(crate) plain: Scheme,
}

/// The schemes an HTTP request may use.
pub(crate) const HTTP_SCHEMES: SchemePair = SchemePair {
    secure: Scheme::Https,
    plain: Scheme::Http,
};

/// The schemes a WebSocket connection may use.
pub(crate) const SOCKET_SCHEMES: SchemePair = SchemePair {
    secure: Scheme::Wss,
    plain: Scheme::Ws,
};

impl Url {
    /// Its scheme.
    #[must_use]
    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// The host: a name in lower case, such as `api.example.com`, or an IPv6 address in
    /// brackets, such as `[::1]`.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The port, the scheme's default if the URL named none.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The path and query, such as `/v1/bars?limit=5`. It starts with `/`.
    #[must_use]
    pub fn target(&self) -> &str {
        &self.target
    }

    /// The host as a `net` grant names it: the host alone on the scheme's default port, and
    /// `host:port` on another.
    pub(crate) fn grant_name(&self) -> String {
        if self.port == self.scheme.default_port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Appends the parameter `name=value` to the query. The caller escapes both, so they keep
    /// to the characters the target allows.
    pub(crate) fn append_query(&mut self, name: &str, value: &str) {
        let separator = if !self.target.contains('?') {
            "?"
        } else if self.target.ends_with(['?', '&']) {
            ""
        } else {
            "&"
        };
        self.target.push_str(separator);
        self.target.push_str(name);
        self.target.push('=');
        self.target.push_str(value);
    }

    /// Whether the URL reaches this machine, the only place plain `http` and `ws` may go.
    pub(crate) fn is_localhost(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
    }

    /// Parses a plugin's URL, which must use one of `schemes`, or says why the host refuses
    /// it.
    ///
    /// The reasons are strings rather than an error enum because they go straight into a
    /// [`HostError`]'s message, and the plugin acts on its kind alone.
    pub(crate) fn parse(url: &str, schemes: SchemePair) -> Result<Self, String> {
        if let Some(c) = url.chars().find(|&c| !is_url_char(c)) {
            return Err(format!("a URL can't hold {c:?}"));
        }
        let found = [schemes.secure, schemes.plain]
            .into_iter()
            .find_map(|scheme| {
                let rest = url.strip_prefix(scheme.name())?.strip_prefix("://")?;
                Some((scheme, rest))
            });
        let Some((scheme, rest)) = found else {
            return Err(format!(
                "a URL must start with {}:// or {}://",
                schemes.secure.name(),
                schemes.plain.name()
            ));
        };
        let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, target) = rest.split_at(authority_end);
        let (host, port) = parse_authority(authority, scheme)?;
        check_percent_escapes(target)?;
        let target = if target.starts_with('/') {
            target.into()
        } else {
            format!("/{target}")
        };
        Ok(Self {
            scheme,
            host,
            port,
            target,
        })
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme.name(), self.host)?;
        if self.port != self.scheme.default_port() {
            write!(f, ":{}", self.port)?;
        }
        f.write_str(&self.target)
    }
}

/// A [`NetBackend`] that answers from responses set beforehand, and keeps each request it
/// was sent. It finishes each call before `request` returns, and tests use it.
///
/// It keeps each connection a plugin opens as a [`CannedSocket`], and each event stream as a
/// [`CannedEventStream`], whose events the test reports. It numbers connections and event
/// streams together from 0, in the order the plugins open them.
///
/// A URL with no response set fails with [`ErrorKind::Failed`], as an unreachable host does.
/// It holds a response to the backend's rules: one with a body past
/// [`MAX_HTTP_RESPONSE_BYTES`] fails with [`ErrorKind::TooLarge`], and one with a status
/// outside 100 to 599 with [`ErrorKind::Failed`].
#[derive(Debug, Default)]
pub struct CannedNet {
    /// The outcome for each URL, as [`Url`] shows it.
    responses: BTreeMap<String, Result<HttpResponse, HostError>>,
    sent: Vec<(String, HttpRequest)>,
    sockets: Vec<CannedSocket>,
    event_streams: Vec<CannedEventStream>,
    /// The id of the next connection or event stream.
    next_socket: u64,
}

/// A connection a plugin opened in a [`CannedNet`]. The test reports its events, and reads what
/// the plugin sent.
#[derive(Debug)]
pub struct CannedSocket {
    /// The number the backend gave it.
    pub id: SocketId,
    /// The id of the plugin that opened it.
    pub plugin: String,
    /// What the plugin asked for.
    pub request: SocketRequest,
    /// Where the test reports the connection's events, until it ends the stream or the host
    /// closes the connection.
    pub events: Option<SocketEvents>,
    /// What the plugin sent, oldest first.
    pub sent: Vec<SentMessage>,
    /// Whether the host closed it.
    pub closed: bool,
}

/// An event stream a plugin opened in a [`CannedNet`]. The test reports its response.
#[derive(Debug)]
pub struct CannedEventStream {
    /// The number the backend gave it.
    pub id: SocketId,
    /// The id of the plugin that opened it.
    pub plugin: String,
    /// What the plugin asked for.
    pub request: HttpRequest,
    /// Where the test reports the response, until it ends the stream or the host closes it.
    pub events: Option<ServerEvents>,
    /// Whether the host closed it.
    pub closed: bool,
}

/// A message a plugin sent on a [`CannedSocket`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SentMessage {
    /// A text message.
    Text(String),
    /// A binary message.
    Binary(Vec<u8>),
}

impl SentMessage {
    /// The message, borrowed as a [`NetBackend`] sends it.
    pub(crate) fn as_socket_message(&self) -> SocketMessage<'_> {
        match self {
            Self::Text(text) => SocketMessage::Text(text),
            Self::Binary(bytes) => SocketMessage::Binary(bytes),
        }
    }
}

impl CannedNet {
    /// A backend with no responses set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers each later request to `url` with `outcome`. `url` is matched as the host shows
    /// it: lower case, with no default port and with a path, such as `https://example.com/`.
    pub fn respond(&mut self, url: &str, outcome: Result<HttpResponse, HostError>) {
        self.responses.insert(url.into(), outcome);
    }

    /// Each request sent so far, with the id of the plugin that sent it, oldest first.
    #[must_use]
    pub fn sent(&self) -> &[(String, HttpRequest)] {
        &self.sent
    }

    /// Each connection opened so far, oldest first.
    pub fn sockets(&mut self) -> &mut [CannedSocket] {
        &mut self.sockets
    }

    /// Each event stream opened so far, oldest first.
    pub fn event_streams(&mut self) -> &mut [CannedEventStream] {
        &mut self.event_streams
    }

    /// The id for the next connection or event stream.
    fn take_socket_id(&mut self) -> SocketId {
        let id = SocketId(self.next_socket);
        self.next_socket += 1;
        id
    }
}

impl NetBackend for CannedNet {
    fn request(&mut self, plugin: &str, request: HttpRequest, done: Completion<HttpResponse>) {
        let url = request.url.to_string();
        self.sent.push((plugin.into(), request));
        let outcome = match self.responses.get(&url) {
            Some(Ok(response)) => check_response(response).map(|()| response.clone()),
            Some(Err(error)) => Err(error.clone()),
            None => Err(HostError {
                kind: ErrorKind::Failed,
                message: format!("no response is set for {url}"),
            }),
        };
        done.finish(outcome);
    }

    fn connect(&mut self, plugin: &str, request: SocketRequest, events: SocketEvents) -> SocketId {
        let id = self.take_socket_id();
        self.sockets.push(CannedSocket {
            id,
            plugin: plugin.into(),
            request,
            events: Some(events),
            sent: Vec::new(),
            closed: false,
        });
        id
    }

    fn send(&mut self, socket: SocketId, message: SocketMessage<'_>) {
        if let Some(socket) = self.sockets.iter_mut().find(|canned| canned.id == socket) {
            socket.sent.push(match message {
                SocketMessage::Text(text) => SentMessage::Text(text.into()),
                SocketMessage::Binary(bytes) => SentMessage::Binary(bytes.into()),
            });
        }
    }

    fn open_event_stream(
        &mut self,
        plugin: &str,
        request: HttpRequest,
        events: ServerEvents,
    ) -> SocketId {
        let id = self.take_socket_id();
        self.event_streams.push(CannedEventStream {
            id,
            plugin: plugin.into(),
            request,
            events: Some(events),
            closed: false,
        });
        id
    }

    fn close(&mut self, socket: SocketId) {
        // Connections and event streams share ids, so at most one of these finds `socket`. The
        // host has ended its stream, so dropping its events reports nothing.
        if let Some(canned) = self.sockets.iter_mut().find(|canned| canned.id == socket) {
            canned.closed = true;
            canned.events = None;
        }
        if let Some(canned) = self
            .event_streams
            .iter_mut()
            .find(|canned| canned.id == socket)
        {
            canned.closed = true;
            canned.events = None;
        }
    }
}

/// Checks a response against the rules every [`NetBackend`] keeps.
fn check_response(response: &HttpResponse) -> Result<(), HostError> {
    if response.body.len() > MAX_HTTP_RESPONSE_BYTES {
        return Err(HostError {
            kind: ErrorKind::TooLarge,
            message: format!(
                "the response body is past the limit of {MAX_HTTP_RESPONSE_BYTES} bytes"
            ),
        });
    }
    if !(100..=599).contains(&response.status) {
        return Err(HostError {
            kind: ErrorKind::Failed,
            message: format!("the server sent status {}", response.status),
        });
    }
    Ok(())
}

/// The request a plugin's HTTP call asks for, if `grants` allow it and its parts pass the
/// checks [`HostServices`](crate::HostServices) lists, or why the host refuses it. It doesn't
/// check the read licence, which the services hold.
pub(crate) fn check_request(
    grants: GrantCheck<'_>,
    method: HttpMethod,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<HttpRequest, HostError> {
    let url = check_url(grants, url, HTTP_SCHEMES)?;
    for (name, value) in headers {
        check_header(name, value).map_err(malformed)?;
    }
    if !body.is_empty() && !method.takes_body() {
        return Err(malformed(format!(
            "a {} request can't have a body",
            method.name()
        )));
    }
    Ok(HttpRequest {
        method,
        url,
        headers: headers
            .iter()
            .map(|&(name, value)| (name.into(), value.into()))
            .collect(),
        body: body.into(),
    })
}

/// The URL `url`, if it uses one of `schemes`, reads one way, and reaches a host `grants`
/// allow, or why the host refuses it.
pub(crate) fn check_url(
    grants: GrantCheck<'_>,
    url: &str,
    schemes: SchemePair,
) -> Result<Url, HostError> {
    let url = Url::parse(url, schemes).map_err(malformed)?;
    if !url.scheme().is_secure() && !url.is_localhost() {
        return Err(denied(format!(
            "plain {} may only reach localhost, not {}; use {}",
            schemes.plain.name(),
            url.host(),
            schemes.secure.name()
        )));
    }
    let host = url.grant_name();
    if !grants.allows(&Permission::Net(alloc::vec![host.clone()])) {
        return Err(denied(format!(
            "the plugin wasn't granted the net permission for {host}"
        )));
    }
    Ok(url)
}

pub(crate) fn malformed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Malformed,
        message,
    }
}

fn denied(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Denied,
        message,
    }
}

/// Checks a plugin's header, or says why the host refuses it.
pub(crate) fn check_header(name: &str, value: &str) -> Result<(), String> {
    if name.is_empty() || !name.chars().all(is_token_char) {
        return Err(format!(
            "{name:?} isn't a header name: letters, digits and !#$%&'*+-.^_`|~"
        ));
    }
    let lower = name.to_ascii_lowercase();
    if RESERVED_HEADERS.contains(&lower.as_str()) {
        return Err(format!("the host sets the {lower} header itself"));
    }
    if value.chars().any(|c| c.is_control() && c != '\t') {
        return Err(format!(
            "the {lower} header's value can't hold a control character, such as a line break"
        ));
    }
    Ok(())
}

/// A character of an HTTP token, which a header name and a subprotocol are (RFC 9110).
pub(crate) fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c)
}

/// Whether RFC 3986 allows `c` in a URL, leaving out `#`: a fragment never reaches the server,
/// and the parsers disagree about what follows one.
fn is_url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~:/?[]@!$&'()*+,;=%".contains(c)
}

/// The host, in lower case, and port of a URL's authority.
fn parse_authority(authority: &str, scheme: Scheme) -> Result<(String, u16), String> {
    if authority.contains('@') {
        return Err("a URL can't hold a user name or password".into());
    }
    let (host, after_host) = if authority.starts_with('[') {
        let end = authority.find(']').map_or(authority.len(), |i| i + 1);
        let (host, after_host) = authority.split_at(end);
        if !is_ipv6_in_brackets(host) {
            return Err(format!("{host:?} isn't an IPv6 address in brackets"));
        }
        (host, after_host)
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (host, after_host) = authority.split_at(end);
        if host.is_empty() || !host.chars().all(is_host_name_char) {
            return Err(format!(
                "a URL's host must be letters, digits, '-' and '.', not {host:?}"
            ));
        }
        (host, after_host)
    };
    let port = match after_host.strip_prefix(':') {
        Some(digits) => parse_port(digits)?,
        None if after_host.is_empty() => scheme.default_port(),
        None => return Err(format!("{after_host:?} can't follow a URL's host")),
    };
    Ok((host.to_ascii_lowercase(), port))
}

/// A host name's characters. `%` is left out because a URL parser decodes it in a host, so
/// `ex%61mple.com` would reach `example.com`.
fn is_host_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '.'
}

fn is_ipv6_in_brackets(host: &str) -> bool {
    host.strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|address| {
            address.contains(':') && address.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
        })
}

fn parse_port(digits: &str) -> Result<u16, String> {
    let invalid = || format!("a URL's port must be 1 to 65535, not {digits:?}");
    if digits.is_empty() || digits.len() > 5 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(invalid());
    }
    digits
        .parse::<u16>()
        .ok()
        .filter(|&port| port != 0)
        .ok_or_else(invalid)
}

/// Checks that each `%` in a URL's path and query starts an escape of two hex digits, which
/// parsers would otherwise read in different ways.
fn check_percent_escapes(target: &str) -> Result<(), String> {
    let bytes = target.as_bytes();
    for (i, _) in target.match_indices('%') {
        let escape = bytes.get(i + 1..i + 3);
        if !escape.is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)) {
            return Err("each '%' in a URL must start an escape such as %2F".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
