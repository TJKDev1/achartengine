//! Streams of server-sent events a plugin follows through the host, behind the `net` permission
//! (DESIGN §8, ADR 0025). The app's [`NetBackend`](crate::NetBackend) sends the request and
//! reports the response's bytes through [`ServerEvents`], and the host parses them into events.

use achart_abi::{ErrorKind, HostError, HttpMethod, SocketEvent};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

use crate::HttpRequest;
use crate::grants::GrantCheck;
use crate::link::Inbox;
use crate::net::{check_request, malformed};
use crate::socket::{MAX_UNREAD_SOCKET_BYTES, SocketEvents, StreamEnded};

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
/// then, and drop the `ServerEvents`.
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
    /// The events of event stream call `id`, which sends `request` and which `inbox` expects
    /// from now on.
    ///
    /// The stream's last id starts as the request's `last-event-id` header, as `EventSource`'s
    /// does when it reconnects, so a plugin that resumes keeps its place until the server sets
    /// a new id.
    pub(crate) fn new(id: u64, inbox: Inbox, request: &HttpRequest) -> Self {
        let last_id = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("last-event-id"))
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        Self {
            events: SocketEvents::new(id, inbox, Vec::new()),
            responded: false,
            parser: EventParser {
                last_id,
                ..EventParser::default()
            },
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
            return self.fail_with(
                ErrorKind::Failed,
                "the app reported the response twice".into(),
            );
        }
        self.responded = true;
        if status != 200 {
            return self.fail_with(
                ErrorKind::Failed,
                alloc::format!("the server answered with status {status}"),
            );
        }
        let media_type = content_type.split(';').next().unwrap_or_default().trim();
        if !media_type.eq_ignore_ascii_case(EVENT_STREAM_TYPE) {
            return self.fail_with(
                ErrorKind::Failed,
                alloc::format!("the server sent {content_type:?}, not {EVENT_STREAM_TYPE}"),
            );
        }
        self.events.opened("")
    }

    /// Reports the next bytes of the response's body. The host passes on each event the bytes
    /// complete.
    ///
    /// # Errors
    ///
    /// [`StreamEnded`] if the host has ended the stream, or this ended it.
    pub fn body(&mut self, bytes: &[u8]) -> Result<(), StreamEnded> {
        if !self.responded {
            return self.fail_with(
                ErrorKind::Failed,
                "the app reported the body before the response".into(),
            );
        }
        for event in self.parser.feed(bytes) {
            self.events.report(Ok(event))?;
        }
        if self.parser.unfinished_bytes() > MAX_UNREAD_SOCKET_BYTES {
            return self.fail_with(
                ErrorKind::TooLarge,
                alloc::format!(
                    "the server sent more than {MAX_UNREAD_SOCKET_BYTES} bytes without ending \
                     an event"
                ),
            );
        }
        Ok(())
    }

    /// Ends the stream: the server ended the response. An event the body left unfinished is
    /// dropped. Before a [`response`](Self::response), this fails the stream, since the plugin
    /// would otherwise read a clean end of a stream that never opened.
    pub fn ended(mut self) {
        if self.responded {
            self.events.closed(1000, "");
        } else {
            let _ended = self.fail_with(
                ErrorKind::Failed,
                "the response ended before the app reported it".into(),
            );
        }
    }

    /// Ends the stream with `error`: the request couldn't be sent, or the response broke off.
    /// Use [`ErrorKind::Failed`] for a network or TLS error.
    pub fn fail(self, error: HostError) {
        self.events.fail(error);
    }

    /// Fails the stream with an error of `kind` and `message`.
    fn fail_with(&mut self, kind: ErrorKind, message: String) -> Result<(), StreamEnded> {
        self.events.report(Err(HostError { kind, message }))
    }
}

/// The checked `GET` for an event stream call, or why the host refuses it. The read licence is
/// left to [`HostServices`](crate::HostServices), which holds it.
pub(crate) fn check_event_stream(
    grants: GrantCheck<'_>,
    url: &str,
    headers: &[(&str, &str)],
) -> Result<HttpRequest, HostError> {
    let request = check_request(grants, HttpMethod::Get, url, headers, &[])?;
    refuse_accept(headers.iter().map(|&(name, _)| name))?;
    Ok(request)
}

/// Refuses an event stream whose headers, named by `names`, set `accept`, which the backend
/// sets itself. The services check the headers again once the plugin's secrets are in.
pub(crate) fn refuse_accept<'n>(mut names: impl Iterator<Item = &'n str>) -> Result<(), HostError> {
    if names.any(|name| name.eq_ignore_ascii_case("accept")) {
        return Err(malformed(
            "the host sets an event stream's accept header itself".into(),
        ));
    }
    Ok(())
}

/// Parses an event stream's body into events, as the HTML standard's event-stream format says.
#[derive(Debug, Default)]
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
    /// The last id the stream set, or the one the request resumed from.
    last_id: String,
}

impl EventParser {
    /// Parses the next bytes of the body, and returns the events they end.
    fn feed(&mut self, bytes: &[u8]) -> Vec<SocketEvent> {
        let mut events = Vec::new();
        let mut rest = bytes;
        // Empty bytes leave the flag for the next bytes that come.
        if !rest.is_empty() && mem::take(&mut self.after_cr) {
            rest = rest.strip_prefix(b"\n").unwrap_or(rest);
        }
        while let Some(end) = rest.iter().position(|&b| b == b'\r' || b == b'\n') {
            let (line, ending) = rest.split_at(end);
            self.line.extend_from_slice(line);
            rest = match ending {
                // A CR at the end of the bytes: a LF that opens the next bytes belongs to it.
                [b'\r'] => {
                    self.after_cr = true;
                    &[]
                }
                // CRLF is one line ending, and so are CR and LF alone.
                [b'\r', b'\n', tail @ ..] | [_, tail @ ..] => tail,
                // `position` found a CR or LF, so `ending` holds at least that.
                [] => &[],
            };
            events.extend(self.end_line());
        }
        self.line.extend_from_slice(rest);
        events
    }

    /// The bytes the parser holds of the event that hasn't ended, counting its id, as
    /// [`SocketEvent::message_bytes`] does once the event ends.
    fn unfinished_bytes(&self) -> usize {
        self.line.len() + self.event.len() + self.data.len() + self.last_id.len()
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
            // A comment's field is "", and unknown fields are ignored. So is `retry`, since the
            // plugin chooses when to connect again.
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
