//! The host's answers to a plugin's host calls (ADR 0014).

use achart_abi::manifest::Permission;
use achart_abi::{ErrorKind, HostError, HostRequest, HostResponse, HttpMethod, LogLevel};
use achart_core::LicenceRule;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;

use crate::link::Inbox;
use crate::memory::check_inside_memory;
use crate::net::{HttpUrl, check_header};
use crate::{
    Completion, Grants, HostCall, HttpRequest, MAX_STORAGE_KEY_BYTES, NetBackend, NodeLink, Plugin,
    PluginError, Region, Scheme, StorageBackend, StorageCall, copy_in, copy_out,
};

/// The largest host call the host reads, in bytes. A longer one would only fill the host's
/// memory.
pub const MAX_HOST_CALL_BYTES: u32 = 64 * 1024;

/// How many lines a [`Logs`] keeps. A plugin that logs more loses its oldest lines.
pub const MAX_LOG_LINES: usize = 1000;

/// How many bytes of messages a [`Logs`] keeps, counted in UTF-8 after it replaces unsafe
/// characters. [`MAX_LOG_LINES`] alone would let 1000 lines of 64 KiB hold 64 MiB per node;
/// with this cap a plugin logging in a loop holds at most 1 MiB of the host's memory between
/// two reads.
pub const MAX_LOG_BYTES: usize = 1024 * 1024;

/// Answers a plugin's host calls. Give each plugin instance its own, which makes it one per
/// node, since a [`PluginNode`](crate::PluginNode) runs one instance.
///
/// A host call is untrusted input: one the host can't read or decode, or doesn't know, or that
/// needs a permission outside the plugin's [`Grants`], gets [`HostResponse::Error`] with the
/// [`ErrorKind`] that says why, and the plugin decides what to do about it. Only a failure to
/// place the answer in plugin memory, or a trap or limit while the host calls the plugin's
/// `alloc` or `free`, stops the plugin's call.
///
/// A call that needs I/O, such as a storage call, gets [`HostResponse::Pending`] with an id
/// these services number from 0, and its result reaches the node through the [`NodeLink`],
/// unless the plugin forgets the call first.
///
/// # HTTP requests
///
/// The services refuse an HTTP request ([`HostRequest::Http`]) before it reaches the
/// [`NetBackend`] if:
///
/// - the plugin's `net` grant doesn't name the URL's host, as `api.example.com` for the
///   scheme's default port or `api.example.com:8443` for another (Denied). Names are compared
///   in lower case, so a manifest should list them so.
/// - the URL is `http`, to anywhere but `localhost`, `127.0.0.1` or `[::1]` (Denied).
/// - the URL isn't `https://` or `http://`, a host and an optional port, path and query, in
///   the characters RFC 3986 allows. It may not hold a user name, a fragment (`#`), a `%` that
///   doesn't start an escape, or a host other than letters, digits, `-` and `.` or an IPv6
///   address in brackets (Malformed). URL parsers read such URLs in different ways, which
///   would let a backend reach a host the check didn't see.
/// - a header's name isn't an HTTP token, its value holds a control character other than tab,
///   or it's one the backend sets itself, such as `host` ([`RESERVED_HEADERS`]) (Malformed).
/// - a `GET` or `HEAD` has a body (Malformed).
/// - the node has read rows whose licence forbids redistributing them, or the services can't
///   tell what it has read because the call came outside Init and Update (Denied). Any part of
///   a request, the URL included, can carry the rows out of the app (ADR 0016, ADR 0022).
///
/// [`RESERVED_HEADERS`]: crate::RESERVED_HEADERS
#[derive(Debug)]
pub struct HostServices {
    logs: Logs,
    grants: Grants,
    link: NodeLink,
    storage: Option<Backend<dyn StorageBackend>>,
    net: Option<Backend<dyn NetBackend>>,
    /// The id of the next pending call.
    next_id: u64,
}

/// A backend the app gave the services, and the plugin's id in it.
struct Backend<B: ?Sized> {
    backend: Rc<RefCell<B>>,
    plugin: String,
}

impl<B: ?Sized> fmt::Debug for Backend<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Backend")
            .field("plugin", &self.plugin)
            .finish_non_exhaustive()
    }
}

impl HostServices {
    /// Services that write the plugin's log lines to `logs` and allow the calls `grants`
    /// allows. Keep a clone of `logs` to read them.
    ///
    /// They have no storage until [`with_storage`](Self::with_storage) gives them some, and no
    /// network until [`with_net`](Self::with_net) does, and fail those calls with
    /// [`ErrorKind::Failed`] until then.
    #[must_use]
    pub fn new(logs: Logs, grants: Grants) -> Self {
        // Every permission reaches outside the graph, so a replay can't run a plugin that has
        // one and expect the same answers.
        let journaled = !grants.permissions().is_empty();
        Self {
            logs,
            grants,
            link: NodeLink::new(journaled),
            storage: None,
            net: None,
            next_id: 0,
        }
    }

    /// The same services, keeping the plugin's store in `backend` under the plugin's id,
    /// `plugin`. Nodes of one plugin share its store, and one backend can hold every plugin's.
    #[must_use]
    pub fn with_storage(self, plugin: &str, backend: Rc<RefCell<dyn StorageBackend>>) -> Self {
        Self {
            storage: Some(Backend {
                backend,
                plugin: plugin.into(),
            }),
            ..self
        }
    }

    /// The same services, sending the plugin's HTTP requests through `backend` under the
    /// plugin's id, `plugin`. One backend can send every plugin's.
    #[must_use]
    pub fn with_net(self, plugin: &str, backend: Rc<RefCell<dyn NetBackend>>) -> Self {
        Self {
            net: Some(Backend {
                backend,
                plugin: plugin.into(),
            }),
            ..self
        }
    }

    /// The permissions these services allow.
    #[must_use]
    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    /// The link to give the plugin's node, in [`PluginNode::new`](crate::PluginNode::new).
    #[must_use]
    pub fn link(&self) -> NodeLink {
        self.link.clone()
    }
}

impl HostCall for HostServices {
    fn host_call(
        &mut self,
        plugin: &mut dyn Plugin,
        ptr: u32,
        len: u32,
    ) -> Result<u64, PluginError> {
        let answer = self.answer(plugin, Region { ptr, len })?;
        // The longest answer is an error message about a host call, far below `u32::MAX`.
        let bytes = answer
            .encode()
            .map_err(|error| PluginError::Abi(error.to_string()))?;
        Ok(copy_in(plugin, &bytes)?.pack())
    }
}

impl HostServices {
    /// The answer to the call in `request`.
    fn answer(
        &mut self,
        plugin: &mut dyn Plugin,
        request: Region,
    ) -> Result<HostResponse, PluginError> {
        let bytes = match read_request(plugin, request)? {
            Ok(bytes) => bytes,
            Err(refusal) => return Ok(HostResponse::Error(refusal)),
        };
        Ok(match HostRequest::decode(&bytes) {
            // Logging and forgetting need no permission.
            Ok(HostRequest::Log { level, message }) => {
                self.logs.push(level, message);
                HostResponse::Done
            }
            Ok(HostRequest::Forget { id }) => {
                if self.link.inbox().forget(id) {
                    HostResponse::Done
                } else {
                    refuse(
                        ErrorKind::Malformed,
                        format!("no host call {id} is waiting for its result"),
                    )
                }
            }
            Ok(HostRequest::StorageGet { key }) => {
                self.start_storage(Some(key), |id, inbox| StorageCall::Get {
                    key: key.into(),
                    done: Completion::new(id, inbox),
                })
            }
            Ok(HostRequest::StorageSet { key, value }) => {
                self.start_storage(Some(key), |id, inbox| StorageCall::Set {
                    key: key.into(),
                    value: value.into(),
                    done: Completion::new(id, inbox),
                })
            }
            Ok(HostRequest::StorageDelete { key }) => {
                self.start_storage(Some(key), |id, inbox| StorageCall::Delete {
                    key: key.into(),
                    done: Completion::new(id, inbox),
                })
            }
            Ok(HostRequest::StorageKeys) => {
                self.start_storage(None, |id, inbox| StorageCall::Keys {
                    done: Completion::new(id, inbox),
                })
            }
            Ok(HostRequest::Http {
                method,
                url,
                headers,
                body,
            }) => match check_http(&self.grants, method, url, &headers, body)
                .and_then(|request| self.check_redistribution().map(|()| request))
            {
                Ok(request) => self.start_http(request),
                Err(refusal) => HostResponse::Error(refusal),
            },
            Err(error) => HostResponse::Error(error),
        })
    }

    /// Checks a storage call's permission and key, then hands the backend the call that
    /// `build_call` makes from the call's id and the inbox its result goes to, and answers
    /// Pending.
    fn start_storage(
        &mut self,
        key: Option<&str>,
        build_call: impl FnOnce(u64, Inbox) -> StorageCall,
    ) -> HostResponse {
        if !self.grants.allows(&Permission::Storage) {
            return refuse(
                ErrorKind::Denied,
                "the plugin wasn't granted the storage permission".into(),
            );
        }
        if let Some(refusal) = key.and_then(refuse_key) {
            return refusal;
        }
        let Some(storage) = &self.storage else {
            return refuse(ErrorKind::Failed, "the app gives plugins no storage".into());
        };
        // Only an app that holds the backend while a plugin runs leaves it borrowed.
        let Ok(mut backend) = storage.backend.try_borrow_mut() else {
            return refuse(
                ErrorKind::Failed,
                "the app is using the storage backend".into(),
            );
        };
        let id = self.next_id;
        self.next_id += 1;
        backend.start(&storage.plugin, build_call(id, self.link.inbox().clone()));
        HostResponse::Pending { id }
    }

    /// Checks that the node may send what it has read outside the app.
    fn check_redistribution(&self) -> Result<(), HostError> {
        let message = match self.link.read_licence().get() {
            Some(licence) => match licence.redistribute {
                LicenceRule::Allowed => return Ok(()),
                LicenceRule::Forbidden => {
                    "the node has read rows whose licence forbids sending them outside the app"
                }
            },
            None => "the host can't tell what the node has read outside Init and Update",
        };
        Err(HostError {
            kind: ErrorKind::Denied,
            message: message.into(),
        })
    }

    /// Hands the backend a request [`check_http`] allowed, and answers Pending.
    fn start_http(&mut self, request: HttpRequest) -> HostResponse {
        let Some(net) = &self.net else {
            return refuse(ErrorKind::Failed, "the app gives plugins no network".into());
        };
        let Ok(mut backend) = net.backend.try_borrow_mut() else {
            return refuse(
                ErrorKind::Failed,
                "the app is using the network backend".into(),
            );
        };
        let id = self.next_id;
        self.next_id += 1;
        backend.request(
            &net.plugin,
            request,
            Completion::new(id, self.link.inbox().clone()),
        );
        HostResponse::Pending { id }
    }
}

/// The request a plugin's HTTP call asks for, if `grants` allow it and its parts are valid (see
/// [`HostServices`]), or why the host refuses it.
fn check_http(
    grants: &Grants,
    method: HttpMethod,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<HttpRequest, HostError> {
    let malformed = |message| HostError {
        kind: ErrorKind::Malformed,
        message,
    };
    let denied = |message| HostError {
        kind: ErrorKind::Denied,
        message,
    };
    let url = HttpUrl::parse(url).map_err(malformed)?;
    if url.scheme() == Scheme::Http && !url.is_localhost() {
        return Err(denied(format!(
            "plain http may only reach localhost, not {}; use https",
            url.host()
        )));
    }
    let host = url.grant_name();
    if !grants.allows(&Permission::Net(alloc::vec![host.clone()])) {
        return Err(denied(format!(
            "the plugin wasn't granted the net permission for {host}"
        )));
    }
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

/// Copies the request in `request` out of plugin memory, or says why the host refuses it.
///
/// A request inside plugin memory is the plugin's buffer, so this frees it, read or not. A
/// request outside plugin memory can't be a buffer from the plugin's `alloc`, and passing it to
/// `free` could trap the plugin, so it's refused and isn't freed. Nor is an empty request,
/// which holds no buffer wherever it points.
fn read_request(
    plugin: &mut dyn Plugin,
    request: Region,
) -> Result<Result<Vec<u8>, HostError>, PluginError> {
    let refusal = |kind, message| Ok(Err(HostError { kind, message }));
    if request.len == 0 {
        return refusal(ErrorKind::Malformed, "the host call is empty".into());
    }
    if let Err(error) = check_inside_memory(plugin, request) {
        return refusal(ErrorKind::Malformed, error.to_string());
    }
    if request.len > MAX_HOST_CALL_BYTES {
        plugin.call("free", &[request.ptr.into(), request.len.into()])?;
        return refusal(
            ErrorKind::TooLarge,
            format!(
                "the host call is {} bytes, past the limit of {MAX_HOST_CALL_BYTES}",
                request.len
            ),
        );
    }
    Ok(Ok(copy_out(plugin, request)?))
}

/// The refusal of a storage key that's empty or longer than [`MAX_STORAGE_KEY_BYTES`], or
/// `None` for a key the backend can take.
fn refuse_key(key: &str) -> Option<HostResponse> {
    if key.is_empty() {
        Some(refuse(
            ErrorKind::Malformed,
            "a storage key can't be empty".into(),
        ))
    } else if key.len() > MAX_STORAGE_KEY_BYTES {
        Some(refuse(
            ErrorKind::TooLarge,
            format!(
                "the storage key is {} bytes, past the limit of {MAX_STORAGE_KEY_BYTES}",
                key.len()
            ),
        ))
    } else {
        None
    }
}

fn refuse(kind: ErrorKind, message: String) -> HostResponse {
    HostResponse::Error(HostError { kind, message })
}

/// A node's log: the lines its plugin wrote with the log host call, oldest first.
///
/// Clones share the same lines, so the app keeps one clone and gives another to the node's
/// [`HostServices`]. They share them through an `Rc<RefCell<_>>`, so a node and its log stay
/// on one thread.
///
/// The log keeps its newest lines, at most [`MAX_LOG_LINES`] of them and [`MAX_LOG_BYTES`] of
/// messages, and counts the ones it dropped. A line longer than [`MAX_LOG_BYTES`] on its own is
/// dropped whole, since keeping it would push out every other line.
///
/// The app may print a message to a terminal or show it in a window, so the log replaces with
/// U+FFFD each control character, such as escape, carriage return or NUL, and each bidi
/// embedding, override and isolate character (U+202A to U+202E, U+2066 to U+2069). A plugin
/// then can't move a terminal's cursor, overwrite earlier output or reverse the text after its
/// message. A newline is a control character too, so each line stays one line.
#[derive(Clone, Debug, Default)]
pub struct Logs {
    book: Rc<RefCell<LogBook>>,
}

/// A line of a node's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// How much the line matters.
    pub level: LogLevel,
    /// The line as the plugin wrote it, with unsafe characters replaced (see [`Logs`]).
    pub message: String,
}

#[derive(Debug, Default)]
struct LogBook {
    lines: VecDeque<LogLine>,
    /// The bytes of the messages in `lines`, at most [`MAX_LOG_BYTES`].
    bytes: usize,
    dropped: u64,
}

impl Logs {
    /// An empty log.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Removes and returns the lines written since the last `take`, oldest first.
    #[must_use]
    pub fn take(&self) -> Vec<LogLine> {
        let mut book = self.book.borrow_mut();
        book.bytes = 0;
        book.lines.drain(..).collect()
    }

    /// How many lines were dropped to keep the log within [`MAX_LOG_LINES`] and
    /// [`MAX_LOG_BYTES`], since it was made.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.book.borrow().dropped
    }

    fn push(&self, level: LogLevel, message: &str) {
        let message = replace_unsafe_characters(message);
        let mut book = self.book.borrow_mut();
        if message.len() > MAX_LOG_BYTES {
            book.dropped += 1;
            return;
        }
        while book.lines.len() == MAX_LOG_LINES || book.bytes + message.len() > MAX_LOG_BYTES {
            let Some(oldest) = book.lines.pop_front() else {
                break;
            };
            book.bytes -= oldest.message.len();
            book.dropped += 1;
        }
        book.bytes += message.len();
        book.lines.push_back(LogLine { level, message });
    }
}

/// `message` with U+FFFD in place of each character that could change how the app shows other
/// text (see [`Logs`]).
fn replace_unsafe_characters(message: &str) -> String {
    message
        .chars()
        .map(|c| {
            if is_unsafe_to_show(c) {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect()
}

fn is_unsafe_to_show(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod storage_tests;

#[cfg(test)]
mod net_tests;
