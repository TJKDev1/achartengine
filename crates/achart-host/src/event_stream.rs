//! Streams of server-sent events a plugin follows through the host, behind the `net` permission
//! (DESIGN §8, ADR 0025). The app's [`NetBackend`](crate::NetBackend) sends the request and
//! reports the response's bytes through [`ServerEvents`], and the host parses them into events.

use achart_abi::{ErrorKind, HostError, HttpMethod, SocketEvent};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use core::{fmt, mem};

use crate::link::Inbox;
use crate::net::{check_request, malformed};
use crate::socket::{MAX_UNREAD_SOCKET_BYTES, SocketEvents, StreamEnded};
use crate::{Grants, HttpRequest};

/// The content type of an event stream, which the backend asks for in the `accept` header and
/// the response must have.
pub const EVENT_STREAM_TYPE: &str = "text/event-stream";

/// How a backend reports the response to an event stream's request. Each event reaches the node
/// in its next update.
///
/// Report the [`response`](Self::response)'s status and content type once, then the body's
/// bytes as they come with [`body`](Self::body), in pieces of any size, then end the stream with
/// [`ended`](Self::ended) or [`fail`](Self::fail). The host parses the bytes into events.
///
/// [`response`](Self::response) and [`body`](Self::body) return [`StreamEnded`] once the host
/// has ended the stream: the plugin closed it, its node was removed, it fell behind (see
/// [`MAX_UNREAD_SOCKET_BYTES`]), or the response wasn't an event stream. Close the connection
/// then, and drop this.
///
/// Dropping it before the stream ended fails the stream with [`ErrorKind::Failed`], so a
/// plugin never waits on a stream the app forgot.
#[derive(Debug)]
pub struct ServerEvents {
    events: SocketEvents,
    /// Whether the backend has reported the response.
    responded: bool,
    parser: EventParser,
}

impl ServerEvents {
    /// The events of event stream call `id`, which `inbox` expects from now on.
    pub(crate) fn new(id: u64, inbox: Inbox) -> Self {
        Self {
            events: SocketEvents::new(id, inbox, Vec::new()),
            responded: false,
            parser: EventParser::default(),
        }
    }

    /// Reports the response's status and its `content-type` header, `""` if it had none. The
    /// stream opens if the status is 200 and the type is [`EVENT_STREAM_TYPE`], with or
    /// without parameters, and fails otherwise.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the host has ended the stream, or this ended it.
    pub fn response(&mut self, status: u16, content_type: &str) -> Result<(), StreamEnded> {
        if self.responded {
            return self.fail_now("the app reported the response twice");
        }
        self.responded = true;
        if status != 200 {
            return self.fail_now(&alloc::format!("the server answered with status {status}"));
        }
        let media_type = content_type.split(';').next().unwrap_or_default().trim();
        if !media_type.eq_ignore_ascii_case(EVENT_STREAM_TYPE) {
            return self.fail_now(&alloc::format!(
                "the server sent {content_type:?}, not {EVENT_STREAM_TYPE}"
            ));
        }
        self.events.opened("")
    }

    /// Reports the next bytes of the response's body. The host passes on each event they end.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the host has ended the stream, or this ended it.
    pub fn body(&mut self, bytes: &[u8]) -> Result<(), StreamEnded> {
        if !self.responded {
            return self.fail_now("the app reported the body before the response");
        }
        for event in self.parser.feed(bytes) {
            self.events.report(Ok(event))?;
        }
        if self.parser.unfinished_bytes() > MAX_UNREAD_SOCKET_BYTES {
            return self.events.report(Err(HostError {
                kind: ErrorKind::TooLarge,
                message: alloc::format!(
                    "the server sent more than {MAX_UNREAD_SOCKET_BYTES} bytes without ending \
                     an event"
                ),
            }));
        }
        Ok(())
    }

    /// Ends the stream: the server ended the response. An event the body left unfinished is
    /// dropped.
    pub fn ended(self) {
        self.events.closed(1000, "");
    }

    /// Ends the stream with `error`: the request couldn't be sent, or the response broke off.
    /// Use [`ErrorKind::Failed`] for a network or TLS error.
    pub fn fail(self, error: HostError) {
        self.events.fail(error);
    }

    /// Fails the stream with [`ErrorKind::Failed`] and `message`.
    fn fail_now(&mut self, message: &str) -> Result<(), StreamEnded> {
        self.events.report(Err(HostError {
            kind: ErrorKind::Failed,
            message: message.into(),
        }))
    }
}

/// The request an event stream call asks for, if `grants` allow it and it passes the checks of
/// a `GET` that [`HostServices`](crate::HostServices) lists, or why the host refuses it. It
/// doesn't check the read licence, which the services hold.
pub(crate) fn check_event_stream(
    grants: &Grants,
    url: &str,
    headers: &[(&str, &str)],
) -> Result<HttpRequest, HostError> {
    let request = check_request(grants, HttpMethod::Get, url, headers, &[])?;
    if headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
    {
        return Err(malformed(
            "the host sets an event stream's accept header itself".into(),
        ));
    }
    Ok(request)
}

/// Parses an event stream's body into events, as the HTML standard's event-stream format says.
#[derive(Default)]
struct EventParser {
    /// The bytes of the line that hasn't ended.
    line: Vec<u8>,
    /// Whether the last line ended in CR, so a LF at the start of the next bytes belongs to it.
    after_cr: bool,
    /// Whether a line has ended, after which a byte order mark is part of a line.
    past_first_line: bool,
    /// The type of the event that hasn't ended, `""` for `message`.
    event: String,
    /// The data of the event that hasn't ended, each line followed by a line feed.
    data: String,
    /// The last id the stream set.
    last_id: String,
}

impl fmt::Debug for EventParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventParser")
            .field("unfinished_bytes", &self.unfinished_bytes())
            .field("last_id", &self.last_id)
            .finish_non_exhaustive()
    }
}

impl EventParser {
    /// Parses the next bytes of the body, and returns the events they end.
    fn feed(&mut self, bytes: &[u8]) -> Vec<SocketEvent> {
        let mut events = Vec::new();
        let mut rest = bytes;
        if mem::take(&mut self.after_cr) {
            rest = rest.strip_prefix(b"\n").unwrap_or(rest);
        }
        while let Some(end) = rest.iter().position(|&b| b == b'\r' || b == b'\n') {
            let (line, ending) = rest.split_at(end);
            self.line.extend_from_slice(line);
            rest = match ending {
                [b'\r'] => {
                    self.after_cr = true;
                    &[]
                }
                // CRLF ends a line, as do CR and LF alone.
                [b'\r', b'\n', tail @ ..] | [_, tail @ ..] | tail @ [] => tail,
            };
            events.extend(self.end_line());
        }
        self.line.extend_from_slice(rest);
        events
    }

    /// The bytes the parser holds of the event that hasn't ended.
    fn unfinished_bytes(&self) -> usize {
        self.line.len() + self.event.len() + self.data.len()
    }

    /// Handles the line that just ended, and returns the event it ends, if any.
    fn end_line(&mut self) -> Option<SocketEvent> {
        let bytes = mem::take(&mut self.line);
        let mut line = bytes.as_slice();
        if !mem::replace(&mut self.past_first_line, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        // CR and LF never occur inside a UTF-8 sequence, so decoding line by line decodes the
        // stream as a whole would.
        let line = String::from_utf8_lossy(line);
        if line.is_empty() {
            return self.dispatch();
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line.as_ref(), ""),
        };
        match field {
            "event" => value.clone_into(&mut self.event),
            "data" => {
                self.data.push_str(value);
                self.data.push('\n');
            }
            "id" if !value.contains('\0') => value.clone_into(&mut self.last_id),
            // A comment's field is "", and the plugin reconnects, so it has no use for `retry`.
            _ => {}
        }
        None
    }

    /// Ends the event, which is dropped if it has no data.
    fn dispatch(&mut self) -> Option<SocketEvent> {
        let event = mem::take(&mut self.event);
        let mut data = mem::take(&mut self.data);
        // Each data line added a line feed, so an event with data ends in one.
        data.pop()?;
        Some(SocketEvent::ServerEvent {
            event: if event.is_empty() {
                "message".to_owned()
            } else {
                event
            },
            data,
            id: self.last_id.clone(),
        })
    }
}

#[cfg(test)]
mod tests;
