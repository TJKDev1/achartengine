//! Host calls: what a plugin asks the host through its `achart::host_call` import (ADR 0014).
//!
//! The plugin writes a [`HostRequest`] into a buffer from its own `alloc` and passes it to
//! `host_call(ptr, len) -> u64`. The host frees the request, and answers with a
//! [`HostResponse`] in a buffer it gets from the plugin's `alloc`, which the plugin frees.
//!
//! A call the host can answer from its own state, such as [`HostRequest::Log`], gets its answer
//! at once. A call that needs I/O will get [`HostResponse::Pending`] with an id, and its result
//! arrives as a [`CallResult`] in a later Update. No call does I/O yet: storage and secrets come
//! with the permissions that guard them (#127).

use alloc::string::String;
use alloc::vec::Vec;

use crate::read::Reader;
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The tags of [`HostRequest`]'s variants.
const LOG: u64 = 0;

/// The tags of [`HostResponse`]'s variants.
const DONE: u64 = 0;
const PENDING: u64 = 1;
const ERROR: u64 = 2;

/// The tags of a [`CallResult`]'s outcome.
const OK: u64 = 0;
const FAILED: u64 = 1;

/// A call from a plugin to the host. It borrows its strings from the bytes it was decoded from,
/// so the host reads a log line without copying it twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostRequest<'a> {
    /// Adds a line to the node's log. It needs no permission, and the host answers
    /// [`HostResponse::Done`].
    Log {
        /// How much the line matters.
        level: LogLevel,
        /// The line.
        message: &'a str,
    },
}

/// How much a log line matters, from [`LogLevel::Error`] down to [`LogLevel::Trace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    /// Something failed.
    Error,
    /// Something looks wrong but the plugin carries on.
    Warn,
    /// Something a user may want to know.
    Info,
    /// Detail for the plugin's author.
    Debug,
    /// More detail than [`LogLevel::Debug`].
    Trace,
}

impl LogLevel {
    const ALL: [Self; 5] = [
        Self::Error,
        Self::Warn,
        Self::Info,
        Self::Debug,
        Self::Trace,
    ];

    /// The level's number on the wire: 0 for [`LogLevel::Error`] up to 4 for
    /// [`LogLevel::Trace`].
    fn tag(self) -> u64 {
        match self {
            Self::Error => 0,
            Self::Warn => 1,
            Self::Info => 2,
            Self::Debug => 3,
            Self::Trace => 4,
        }
    }

    fn from_tag(tag: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.tag() == tag)
    }
}

impl HostRequest<'_> {
    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a string is longer than `u32::MAX` bytes.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Log { level, message } => {
                writer.array(3);
                writer.uint(LOG);
                writer.uint(level.tag());
                writer.str(message);
            }
        }
        writer.finish()
    }
}

impl<'a> HostRequest<'a> {
    /// Decodes a request. The host gets these bytes from a plugin, so an unknown call or a
    /// malformed one is an error here, which the host answers with [`HostResponse::Error`].
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one request.
    pub fn decode(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a host call: an array")?;
        let tag = reader.uint("a host call's tag: 0")?;
        let request = match (tag, fields) {
            (LOG, 3) => Self::Log {
                level: read_level(&mut reader)?,
                message: reader.str("a log message: a str")?,
            },
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a host call: tag 0, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(request)
    }
}

fn read_level(reader: &mut Reader<'_>) -> Result<LogLevel, DecodeError> {
    let at = reader.at();
    let tag = reader.uint("a log level: an integer")?;
    LogLevel::from_tag(tag).ok_or(DecodeError::Malformed {
        expected: "a log level: 0 to 4",
        at,
    })
}

/// The host's answer to a [`HostRequest`], which `host_call` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostResponse {
    /// The host did what the call asked, and has nothing to return.
    Done,
    /// The call needs I/O. Its result arrives as a [`CallResult`] with this id in a later
    /// Update. The host numbers a plugin's pending calls without reusing an id.
    Pending {
        /// The call's id.
        id: u64,
    },
    /// Why the host refused the call: it couldn't decode it, doesn't know it, or the plugin
    /// lacks the permission it needs.
    Error(String),
}

impl HostResponse {
    /// Encodes the response.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if the error message is longer than `u32::MAX` bytes.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Done => {
                writer.array(1);
                writer.uint(DONE);
            }
            Self::Pending { id } => {
                writer.array(2);
                writer.uint(PENDING);
                writer.uint(*id);
            }
            Self::Error(message) => {
                writer.array(2);
                writer.uint(ERROR);
                writer.str(message);
            }
        }
        writer.finish()
    }

    /// Decodes a response.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one response.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a host call's answer: an array")?;
        let tag = reader.uint("a host call's answer's tag: 0 to 2")?;
        let response = match (tag, fields) {
            (DONE, 1) => Self::Done,
            (PENDING, 2) => Self::Pending {
                id: reader.uint("a call id: an integer")?,
            },
            (ERROR, 2) => Self::Error(reader.str("an error message: a str")?.into()),
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a host call's answer: tag 0 to 2, with its fields",
                    at: 0,
                });
            }
        };
        reader.end()?;
        Ok(response)
    }
}

/// The result of a call the host answered with [`HostResponse::Pending`], delivered in a later
/// Update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallResult {
    /// The id from [`HostResponse::Pending`].
    pub id: u64,
    /// The call's value, encoded as its kind of call says, or why the I/O failed.
    pub outcome: Result<Vec<u8>, String>,
}

/// Writes the results as `[[id, 0, value: bin] or [id, 1, message: str], ...]`.
pub(crate) fn write_results(writer: &mut Writer, results: &[CallResult]) {
    writer.array(results.len());
    for result in results {
        writer.array(3);
        writer.uint(result.id);
        match &result.outcome {
            Ok(value) => {
                writer.uint(OK);
                writer.bin_len(value.len());
                writer.raw(value);
            }
            Err(message) => {
                writer.uint(FAILED);
                writer.str(message);
            }
        }
    }
}

pub(crate) fn read_results(reader: &mut Reader<'_>) -> Result<Vec<CallResult>, DecodeError> {
    let len = reader.array("a list of call results: an array")?;
    let mut results = reader.vec_for(len);
    for _ in 0..len {
        reader.fields(3, "a call result: an array of 3 fields")?;
        let id = reader.uint("a call id: an integer")?;
        let at = reader.at();
        let outcome = match reader.uint("a call result's outcome: 0 or 1")? {
            OK => Ok(reader.bin("a call's value: a bin")?.to_vec()),
            FAILED => Err(reader.str("why a call failed: a str")?.into()),
            _ => {
                return Err(DecodeError::Malformed {
                    expected: "a call result's outcome: 0 or 1",
                    at,
                });
            }
        };
        results.push(CallResult { id, outcome });
    }
    Ok(results)
}

#[cfg(test)]
mod tests;
