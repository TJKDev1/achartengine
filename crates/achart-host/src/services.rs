//! The host's answers to a plugin's host calls (ADR 0014).

use achart_abi::{ErrorKind, HostError, HostRequest, HostResponse, LogLevel};
use achart_core::Licence;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use crate::memory::check_inside_memory;
use crate::{Grants, HostCall, Plugin, PluginError, Region, copy_in, copy_out};

/// The largest host call the host reads, in bytes. A log line is the only call, and a
/// longer one would only fill the host's memory.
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
#[derive(Debug)]
pub struct HostServices {
    logs: Logs,
    grants: Grants,
    read_licence: ReadLicence,
}

impl HostServices {
    /// Services that write the plugin's log lines to `logs` and allow the calls `grants`
    /// allows. Keep a clone of `logs` to read them.
    #[must_use]
    pub fn new(logs: Logs, grants: Grants) -> Self {
        Self {
            logs,
            grants,
            read_licence: ReadLicence::default(),
        }
    }

    /// The permissions these services allow.
    #[must_use]
    pub fn grants(&self) -> &Grants {
        &self.grants
    }

    /// The handle these services read the node's licence rules from during an update. Give it
    /// to the node with [`PluginNode::with_read_licence`](crate::PluginNode::with_read_licence).
    #[must_use]
    pub fn read_licence(&self) -> ReadLicence {
        self.read_licence.clone()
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
    ///
    /// A request inside plugin memory is the plugin's buffer, so this frees it, read or not. A
    /// request outside plugin memory can't be a buffer from the plugin's `alloc`, and passing it
    /// to `free` could trap the plugin, so it gets an Error answer and isn't freed. Nor is an
    /// empty request, which holds no buffer wherever it points.
    fn answer(
        &mut self,
        plugin: &mut dyn Plugin,
        request: Region,
    ) -> Result<HostResponse, PluginError> {
        if request.len == 0 {
            return Ok(refuse(
                ErrorKind::Malformed,
                "the host call is empty".into(),
            ));
        }
        if let Err(error) = check_inside_memory(plugin, request) {
            return Ok(refuse(ErrorKind::Malformed, error.to_string()));
        }
        if request.len > MAX_HOST_CALL_BYTES {
            plugin.call("free", &[request.ptr.into(), request.len.into()])?;
            return Ok(refuse(
                ErrorKind::TooLarge,
                format!(
                    "the host call is {} bytes, past the limit of {MAX_HOST_CALL_BYTES}",
                    request.len
                ),
            ));
        }
        let bytes = copy_out(plugin, request)?;
        Ok(match HostRequest::decode(&bytes) {
            // Logging needs no permission.
            Ok(HostRequest::Log { level, message }) => {
                self.logs.push(level, message);
                HostResponse::Done
            }
            Err(error) => HostResponse::Error(error),
        })
    }
}

fn refuse(kind: ErrorKind, message: String) -> HostResponse {
    HostResponse::Error(HostError { kind, message })
}

/// The licence rules of what a node has read, while its plugin updates (ADR 0016).
///
/// A [`PluginNode`](crate::PluginNode) sets it to the update's
/// [`Context::read_licence`](achart_core::Context::read_licence) for as long as the plugin
/// handles the Update request, and clears it after. It stays empty during an update whose
/// context doesn't know the rules. The graph is busy during the update, so
/// this is how a host call made then, such as a sink's write (#152), learns what the plugin
/// may do with the rows it holds.
///
/// Clones share one value, like [`Logs`]: [`HostServices`] keeps one and the node gets another.
#[derive(Clone, Debug, Default)]
pub struct ReadLicence {
    current: Rc<Cell<Option<Licence>>>,
}

impl ReadLicence {
    /// The rules of the update running now. `None` outside an update, such as during Init, or
    /// when no node was given this handle, so a check should refuse on `None`.
    #[must_use]
    pub fn get(&self) -> Option<Licence> {
        self.current.get()
    }

    pub(crate) fn set(&self, licence: Option<Licence>) {
        self.current.set(licence);
    }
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
