//! HTTP requests through the host, which need the `net` permission for the URL's host
//! (DESIGN §8, ADR 0022).
//!
//! The host sends the request and returns the response with a later update, through the
//! [`Token`] each function returns. A response with any status, 404 or 500 included, is an
//! [`HttpResponse`]. The result fails when no response came, such as when the host couldn't
//! connect, with [`ErrorKind::Failed`].
//!
//! The host refuses the call, and the function returns a [`HostError`], if:
//!
//! - the manifest's `net` list, as the user approved it, doesn't name the URL's host
//!   ([`ErrorKind::Denied`]). List `api.example.com` for its default port, and
//!   `api.example.com:8443` for another, in lower case.
//! - the URL isn't `https://`. `http://` may only reach `localhost`, `127.0.0.1` and `[::1]`
//!   ([`ErrorKind::Denied`]).
//! - the URL holds a user name, a fragment (`#`), a space, a character outside ASCII or a `%`
//!   that doesn't start an escape, or it sets a header the host sets itself, such as `host` or
//!   `content-length`, or a `GET` or `HEAD` has a body ([`ErrorKind::Malformed`]).
//!
//! The host follows no redirects: a 3xx response comes back as it is, and the plugin can send a
//! new request to its `location`, which the host checks again. The response body is at most
//! 16 MiB.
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
