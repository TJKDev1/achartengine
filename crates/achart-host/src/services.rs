//! The host's answers to a plugin's host calls (ADR 0014).

use achart_abi::{HostRequest, HostResponse, LogLevel};
use alloc::collections::VecDeque;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::{HostCall, Plugin, PluginError, Region, copy_in, copy_out};

/// The largest host call the host reads, in bytes. A log line is the only call, and a
/// longer one would only fill the host's memory.
pub const MAX_HOST_CALL_BYTES: u32 = 64 * 1024;

/// How many lines a [`Logs`] keeps. A plugin that logs more loses its oldest lines, so a
/// plugin logging in a loop can't fill the host's memory between two reads.
pub const MAX_LOG_LINES: usize = 1000;

/// Answers a plugin's host calls. Give each plugin instance its own, which makes it one per
/// node, since a [`PluginNode`](crate::PluginNode) runs one instance.
///
/// A host call is untrusted input: one the host can't read or decode, or doesn't know, gets
/// [`HostResponse::Error`], and the plugin decides what to do about it. Only a failure to place
/// the answer in plugin memory, or a trap or limit while the host calls the plugin's `alloc` or
/// `free`, stops the plugin's call.
#[derive(Debug)]
pub struct HostServices {
    logs: Logs,
}

impl HostServices {
    /// Services that write the plugin's log lines to `logs`. Keep a clone of `logs` to read
    /// them.
    #[must_use]
    pub fn new(logs: Logs) -> Self {
        Self { logs }
    }

    /// The answer to the call in `request`, which this frees in the plugin.
    fn answer(
        &mut self,
        plugin: &mut dyn Plugin,
        request: Region,
    ) -> Result<HostResponse, PluginError> {
        if request.len > MAX_HOST_CALL_BYTES {
            plugin.call("free", &[request.ptr.into(), request.len.into()])?;
            return Ok(HostResponse::Error(format!(
                "the host call is {} bytes, past the limit of {MAX_HOST_CALL_BYTES}",
                request.len
            )));
        }
        let bytes = match copy_out(plugin, request) {
            Ok(bytes) => bytes,
            Err(error @ PluginError::OutOfBounds { .. }) => {
                return Ok(HostResponse::Error(error.to_string()));
            }
            Err(error) => return Err(error),
        };
        Ok(match HostRequest::decode(&bytes) {
            Ok(HostRequest::Log { level, message }) => {
                self.logs.push(level, message);
                HostResponse::Done
            }
            Err(error) => HostResponse::Error(format!("couldn't decode the host call: {error}")),
        })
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

/// A node's log: the lines its plugin wrote with the log host call, oldest first.
///
/// Clones share the same lines, so the app keeps one clone and gives another to the node's
/// [`HostServices`]. It keeps the last [`MAX_LOG_LINES`] lines and counts the ones it dropped.
#[derive(Clone, Debug, Default)]
pub struct Logs {
    book: Rc<RefCell<LogBook>>,
}

/// A line of a node's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// How much the line matters.
    pub level: LogLevel,
    /// The line, as the plugin wrote it.
    pub message: String,
}

#[derive(Debug, Default)]
struct LogBook {
    lines: VecDeque<LogLine>,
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
        self.book.borrow_mut().lines.drain(..).collect()
    }

    /// How many lines were dropped to keep the log at [`MAX_LOG_LINES`], since it was made.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.book.borrow().dropped
    }

    fn push(&self, level: LogLevel, message: &str) {
        let mut book = self.book.borrow_mut();
        if book.lines.len() == MAX_LOG_LINES {
            book.lines.pop_front();
            book.dropped += 1;
        }
        book.lines.push_back(LogLine {
            level,
            message: message.into(),
        });
    }
}

#[cfg(test)]
mod tests;
