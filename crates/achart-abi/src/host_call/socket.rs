//! The types of a WebSocket connection a plugin opens through the host: the messages it sends,
//! and the events that reach it (ADR 0024), which an event stream's call gets too (ADR 0025).

use alloc::string::String;
use alloc::vec::Vec;

use super::CallValue;
use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// A message a plugin sends on a connection. It borrows its text or bytes from the call it's in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketMessage<'a> {
    /// A text message.
    Text(&'a str),
    /// A binary message.
    Binary(&'a [u8]),
}

// What a decoder expects of a message's text or bytes, in a send call or an event.
const EXPECTED_TEXT: &str = "a text message: a str";
const EXPECTED_BINARY: &str = "a binary message: a bin";

// The tags of a `SocketMessage`.
const TEXT_MESSAGE: u64 = 0;
const BINARY_MESSAGE: u64 = 1;

/// Writes the start of a connect call, `[tag, url: str, protocols: [str, ...], secrets]`, up to
/// its secret uses, which the caller writes.
pub(crate) fn write_connect(writer: &mut Writer, tag: u64, url: &str, protocols: &[&str]) {
    writer.array(4);
    writer.uint(tag);
    writer.str(url);
    writer.array(protocols.len());
    for protocol in protocols {
        writer.str(protocol);
    }
}

/// Writes the start of a send call, `[tag, id, message, secrets]`, up to its secret uses, which
/// the caller writes.
pub(crate) fn write_send(writer: &mut Writer, tag: u64, id: u64, message: SocketMessage<'_>) {
    writer.array(4);
    writer.uint(tag);
    writer.uint(id);
    write_message(writer, message);
}

/// Writes a message as `[0, text: str]` or `[1, bytes: bin]`.
fn write_message(writer: &mut Writer, message: SocketMessage<'_>) {
    writer.array(2);
    match message {
        SocketMessage::Text(text) => {
            writer.uint(TEXT_MESSAGE);
            writer.str(text);
        }
        SocketMessage::Binary(bytes) => {
            writer.uint(BINARY_MESSAGE);
            writer.bin_len(bytes.len());
            writer.raw(bytes);
        }
    }
}

/// Reads a message [`write_message`] wrote.
pub(crate) fn read_message<'a>(reader: &mut Reader<'a>) -> Result<SocketMessage<'a>, DecodeError> {
    const EXPECTED: &str = "a socket message: [0, str] or [1, bin]";
    reader.fields(2, EXPECTED)?;
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        TEXT_MESSAGE => Ok(SocketMessage::Text(reader.str(EXPECTED_TEXT)?)),
        BINARY_MESSAGE => Ok(SocketMessage::Binary(reader.bin(EXPECTED_BINARY)?)),
        _ => Err(DecodeError::Malformed {
            expected: EXPECTED,
            at,
        }),
    }
}

/// Something that happened on a connection, the value of each result of a connect call or an
/// event stream call.
///
/// [`SocketEvent::Closed`] is a connection's last event. A failed result ends it too, when the
/// connection couldn't open, broke, or fell behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SocketEvent {
    /// The connection opened, and the plugin may send on it. An event stream opens when its
    /// response comes, and takes no sends.
    Opened {
        /// The subprotocol the server chose from those the plugin offered, or `""` for none.
        protocol: String,
    },
    /// The server sent a text message.
    Text(String),
    /// The server sent a binary message.
    Binary(Vec<u8>),
    /// The server closed the connection, which ends it. An event stream ends with code 1000
    /// and the reason `""` when the server ends the response.
    Closed {
        /// The close frame's code, such as 1000 for a normal close, or 1005 if the frame had
        /// none.
        code: u16,
        /// The close frame's reason, `""` for none.
        reason: String,
    },
    /// The server sent an event on an event stream (ADR 0025).
    ServerEvent {
        /// The event's type, `message` if the server named none.
        event: String,
        /// The event's data: its `data` lines, joined with line feeds.
        data: String,
        /// The last id the stream set, or else the `last-event-id` the request sent, `""` if
        /// neither. Send it as `last-event-id` to resume after connecting again.
        id: String,
    },
}

// The tags of a `SocketEvent`.
const OPENED: u64 = 0;
const TEXT: u64 = 1;
const BINARY: u64 = 2;
const CLOSED: u64 = 3;
const SERVER_EVENT: u64 = 4;

impl SocketEvent {
    /// Whether the event is the connection's last.
    #[must_use]
    pub fn ends_stream(&self) -> bool {
        match self {
            Self::Closed { .. } => true,
            Self::Opened { .. } | Self::Text(_) | Self::Binary(_) | Self::ServerEvent { .. } => {
                false
            }
        }
    }

    /// The bytes of the message it carries, 0 for an event that carries none. A server event's
    /// are those of its type, data and id. The host counts these against the bytes a node may
    /// hold unread.
    #[must_use]
    pub fn message_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Binary(bytes) => bytes.len(),
            Self::ServerEvent { event, data, id } => event.len() + data.len() + id.len(),
            Self::Opened { .. } | Self::Closed { .. } => 0,
        }
    }
}

impl CallValue for SocketEvent {
    fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Opened { protocol } => {
                writer.array(2);
                writer.uint(OPENED);
                writer.str(protocol);
            }
            Self::Text(text) => {
                writer.array(2);
                writer.uint(TEXT);
                writer.str(text);
            }
            Self::Binary(bytes) => {
                writer.array(2);
                writer.uint(BINARY);
                writer.bin_len(bytes.len());
                writer.raw(bytes);
            }
            Self::Closed { code, reason } => {
                writer.array(3);
                writer.uint(CLOSED);
                writer.uint((*code).into());
                writer.str(reason);
            }
            Self::ServerEvent { event, data, id } => {
                writer.array(4);
                writer.uint(SERVER_EVENT);
                writer.str(event);
                writer.str(data);
                writer.str(id);
            }
        }
        writer.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        const EXPECTED: &str = "a socket event: tag 0 to 4, with its fields";
        let mut reader = Reader::new(bytes);
        let fields = reader.array(EXPECTED)?;
        let tag = reader.uint(EXPECTED)?;
        let event = match (tag, fields) {
            (OPENED, 2) => Self::Opened {
                protocol: reader.str("a subprotocol: a str")?.into(),
            },
            (TEXT, 2) => Self::Text(reader.str(EXPECTED_TEXT)?.into()),
            (BINARY, 2) => Self::Binary(reader.bin(EXPECTED_BINARY)?.to_vec()),
            (CLOSED, 3) => Self::Closed {
                code: read_code(&mut reader)?,
                reason: reader.str("a close reason: a str")?.into(),
            },
            (SERVER_EVENT, 4) => Self::ServerEvent {
                event: reader.str("an event type: a str")?.into(),
                data: reader.str("an event's data: a str")?.into(),
                id: reader.str("an event id: a str")?.into(),
            },
            _ => {
                return Err(DecodeError::Malformed {
                    expected: EXPECTED,
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(event)
    }
}

fn read_code(reader: &mut Reader<'_>) -> Result<u16, DecodeError> {
    const EXPECTED: &str = "a close code: 0 to 65535";
    let at = reader.at();
    u16::try_from(reader.uint(EXPECTED)?).map_err(|_too_big| DecodeError::Malformed {
        expected: EXPECTED,
        at,
    })
}

#[cfg(test)]
mod tests;
