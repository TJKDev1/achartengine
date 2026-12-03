//! HTTP requests through the host, which need the `net` permission for the URL's host
//! (DESIGN §8, ADR 0022).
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
//! [`ErrorKind::Failed`]: super::ErrorKind::Failed
//! [`ErrorKind::Denied`]: super::ErrorKind::Denied
//! [`ErrorKind::Malformed`]: super::ErrorKind::Malformed

use achart_abi::HostRequest;

use super::{HostError, HttpMethod, HttpResponse, Token, start};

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
