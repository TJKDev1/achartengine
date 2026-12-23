//! Why the host stopped a plugin's instance, and the record each instance keeps of it (#983).

use core::fmt;

use achart_core::Timestamp;
use alloc::rc::Rc;

use crate::{Logs, PluginError};

/// Why the host stopped an instance of a plugin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// A call used up its fuel or passed its deadline.
    RanTooLong,
    /// The instance needed more memory than it may have.
    OutOfMemory,
    /// The instance failed in another way: it trapped, broke the ABI, or answered a message it
    /// can't run without, such as the shell's Start, with an error.
    Crashed,
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RanTooLong => "ran too long",
            Self::OutOfMemory => "ran out of memory",
            Self::Crashed => "crashed",
        })
    }
}

impl From<&PluginError> for StopReason {
    fn from(error: &PluginError) -> Self {
        match error {
            PluginError::OutOfFuel | PluginError::DeadlineExceeded => Self::RanTooLong,
            PluginError::OutOfMemory => Self::OutOfMemory,
            PluginError::InvalidModule(_)
            | PluginError::NoSuchExport(_)
            | PluginError::OutOfBounds { .. }
            | PluginError::Abi(_)
            | PluginError::Trap(_) => Self::Crashed,
        }
    }
}

/// That the host stopped an instance of a plugin, from [`Logs::stopped`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stopped {
    /// Why.
    pub reason: StopReason,
    /// When, or `None` if the log has no [clock](Logs::set_clock).
    pub at: Option<Timestamp>,
}

/// Whether one instance of a plugin is stopped, from [`Logs::stop_record`].
///
/// The instance's calls into the plugin note a stop here, with a line in the log, and clear it
/// once the instance runs again. Clones share one record. When the last one drops, the instance
/// is gone and its stop with it, so the plugin no longer counts as stopped for it.
#[derive(Clone, Debug)]
pub struct StopRecord(Rc<Instance>);

#[derive(Debug)]
struct Instance {
    logs: Logs,
    /// Tells the instance from the others in the log.
    number: u64,
}

impl StopRecord {
    pub(crate) fn new(logs: Logs) -> Self {
        let number = logs.number_instance();
        Self(Rc::new(Instance { logs, number }))
    }

    /// Why and when the instance stopped, or `None` while it runs.
    #[must_use]
    pub fn stopped(&self) -> Option<Stopped> {
        self.0.logs.stop_of(self.0.number)
    }

    /// Notes that the instance stopped for `reason`, unless it is stopped already.
    pub(crate) fn note(&self, reason: StopReason) {
        self.0.logs.note_stop(self.0.number, reason);
    }

    /// Notes that the instance runs.
    pub(crate) fn clear(&self) {
        self.0.logs.clear_stop(self.0.number);
    }
}

impl Default for StopRecord {
    fn default() -> Self {
        Self::new(Logs::new())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.logs.clear_stop(self.number);
    }
}

#[cfg(test)]
mod tests;
