//! HTTP requests a plugin sends through the host, behind the `net` permission (DESIGN §8,
//! ADR 0022).

use achart_abi::{ErrorKind, HostError, HttpMethod, HttpResponse};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use crate::Completion;

/// The longest response body a [`NetBackend`] may deliver, in bytes. The response travels to
/// the plugin inside an Update and is copied into plugin memory, so a backend stops reading a
/// longer body and fails the call with [`ErrorKind::TooLarge`]. 16 MiB holds about 150,000
/// bars as JSON, more than the 1,000 to 5,000 that exchange APIs return a page.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Where the app sends plugins' HTTP requests.
/// [`HostServices`](crate::HostServices) checks a request's permission, URL and headers, then
/// hands it to the backend with the plugin's id. The desktop app sends it with an HTTP client,
/// and a browser with `fetch`.
///
/// A backend may finish a request's [`Completion`] before `request` returns, or later, once the
/// response has come. The host checked the request against the plugin's grants, so the backend
/// must send it as it is, and:
///
/// - **follow no redirects.** A redirect may lead to a host the plugin wasn't granted, so the
///   plugin gets the 3xx response and sends a new request, which the host checks again.
/// - **keep nothing between requests** that one plugin could read through another: no cookie
///   jar, no credentials of its own, and no cache shared between plugins.
/// - **give up after a timeout** of its choosing, and fail the call with
///   [`ErrorKind::Failed`]. The host has no clock (DESIGN §7).
/// - **stop reading a body past [`MAX_HTTP_RESPONSE_BYTES`]** and fail the call with
///   [`ErrorKind::TooLarge`].
/// - **give header names in lower case**, in the order the server sent them.
///
/// It fails the call with [`ErrorKind::Failed`] when no response came, such as when the host
/// can't be reached or TLS fails. A response with any status, 404 or 500 included, is a value.
pub trait NetBackend {
    /// Sends `request` for the plugin with id `plugin`. Finish `done` with the response.
    fn request(&mut self, plugin: &str, request: HttpRequest, done: Completion<HttpResponse>);
}

/// An HTTP request the host has checked, for a [`NetBackend`] to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    /// The method.
    pub method: HttpMethod,
    /// Where to send it.
    pub url: HttpUrl,
    /// The headers, as name and value, in the plugin's order. None is one the backend sets
    /// itself, such as `host` or `content-length` (see [`RESERVED_HEADERS`]).
    pub headers: Vec<(String, String)>,
    /// The body, empty for none. Always empty for `GET` and `HEAD`.
    pub body: Vec<u8>,
}

/// The headers a plugin may not set, in lower case, because the backend sets them from the URL
/// and the body, or because they control the connection rather than the request. A plugin that
/// set `host` could reach a server other than the one its grant names.
pub const RESERVED_HEADERS: [&str; 11] = [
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

/// The URL of an HTTP request, which the host parsed and checked. Its parts can mean only one
/// thing, so the backend's URL parser reaches the same host as the host's check did: see
/// [`HostServices`](crate::HostServices) for what a plugin's URL may hold.
///
/// It shows as the URL to send, with the default port left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpUrl {
    scheme: Scheme,
    /// A name in lower case, `localhost` or an IPv6 address in brackets.
    host: String,
    port: u16,
    /// The path and query, starting with `/`, in characters RFC 3986 allows.
    target: String,
}

/// The scheme of an [`HttpUrl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scheme {
    /// `http`, which only reaches localhost.
    Http,
    /// `https`.
    Https,
}

impl Scheme {
    /// The scheme's name, as a URL spells it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    /// The port a URL with this scheme reaches when it names none.
    #[must_use]
    pub fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
        }
    }
}

impl HttpUrl {
    /// Whether it's `https` or `http`.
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

    /// Whether the URL reaches this machine, the only place plain `http` may go.
    pub(crate) fn is_localhost(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "[::1]")
    }

    /// Parses a plugin's URL, or says why the host refuses it.
    pub(crate) fn parse(url: &str) -> Result<Self, String> {
        if let Some(c) = url.chars().find(|&c| !is_url_char(c)) {
            return Err(format!("a URL can't hold {c:?}"));
        }
        let (scheme, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (Scheme::Https, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (Scheme::Http, rest)
        } else {
            return Err("a URL must start with https:// or http://".into());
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

impl fmt::Display for HttpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme.name(), self.host)?;
        if self.port != self.scheme.default_port() {
            write!(f, ":{}", self.port)?;
        }
        f.write_str(&self.target)
    }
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
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']').map_or(authority.len(), |i| i + 1);
        let (host, after) = authority.split_at(end);
        if !is_ipv6_in_brackets(host) {
            return Err(format!("{host:?} isn't an IPv6 address in brackets"));
        }
        (host, after)
    } else {
        let end = authority.find(':').unwrap_or(authority.len());
        let (host, after) = authority.split_at(end);
        if host.is_empty() || !host.chars().all(is_host_name_char) {
            return Err(format!(
                "a URL's host must be letters, digits, '-' and '.', not {host:?}"
            ));
        }
        (host, after)
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => scheme.default_port(),
        Some(digits) => parse_port(digits)?,
        None => return Err(format!("{port:?} can't follow a URL's host")),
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

/// A character of an HTTP token, which a header name is (RFC 9110).
fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c)
}

/// A [`NetBackend`] that answers from responses set beforehand, and keeps each request it
/// was sent. It finishes each call before `request` returns. Tests use it, and so can an app
/// that shows a plugin's requests without sending them.
///
/// A URL with no response set fails with [`ErrorKind::Failed`], as an unreachable host does.
#[derive(Clone, Debug, Default)]
pub struct CannedNet {
    /// The outcome for each URL, as [`HttpUrl`] shows it.
    responses: BTreeMap<String, Result<HttpResponse, HostError>>,
    sent: Vec<(String, HttpRequest)>,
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
}

impl NetBackend for CannedNet {
    fn request(&mut self, plugin: &str, request: HttpRequest, done: Completion<HttpResponse>) {
        let url = request.url.to_string();
        self.sent.push((plugin.into(), request));
        let outcome = match self.responses.get(&url) {
            Some(Ok(response)) if response.body.len() > MAX_HTTP_RESPONSE_BYTES => Err(HostError {
                kind: ErrorKind::TooLarge,
                message: format!(
                    "the response body is past the limit of {MAX_HTTP_RESPONSE_BYTES} bytes"
                ),
            }),
            Some(outcome) => outcome.clone(),
            None => Err(HostError {
                kind: ErrorKind::Failed,
                message: format!("no response is set for {url}"),
            }),
        };
        done.finish(outcome);
    }
}

#[cfg(test)]
mod tests;
