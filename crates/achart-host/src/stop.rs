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
    /// The instance was refused memory and couldn't go on.
    ///
    /// For a call that trapped, this is the runtime's best guess, since a plugin that handles a
    /// refusal and fails later can end in the same trap (ADR 0014).
    OutOfMemory,
    /// The instance failed in another way: it trapped, broke the ABI, or is a shell that
    /// answered a message it can't run without, such as Start, with an error.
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

/// What a plugin's instance runs as. A stop that outlives its instance holds until the plugin
/// starts one of the same role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceRole {
    /// A node of the graph, a panel's included.
    Node,
    /// A series of the graph.
    Series,
    /// A drawing tool.
    Tool,
    /// The app's shell.
    Shell,
    /// A source's catalog.
    Catalog,
    /// A source's quotes.
    Quotes,
    /// A palette provider.
    Palette,
}

/// Why an instance runs that isn't the user's: its stop says nothing about the plugin they use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trial {
    /// A new build of the plugin, which takes the old one's place only if it starts.
    NewBuild,
    /// A check of what the plugin can do, after which the instance is dropped.
    Check,
}

/// The host's line in the log for a stop for `reason`.
pub(crate) fn stop_line(trial: Option<Trial>, reason: StopReason) -> alloc::string::String {
    match trial {
        None => alloc::format!("Stopped: {reason}"),
        Some(Trial::NewBuild) => alloc::format!("The new build stopped: {reason}"),
        Some(Trial::Check) => alloc::format!("Stopped in a check: {reason}"),
    }
}

/// Whether one instance of a plugin is stopped, from [`Logs::stop_record`].
///
/// The instance's calls into the plugin note a stop here, with a line in the log, and clear it
/// once the instance runs again. Clones share one record. When the last one drops, the instance
/// is gone and its stop with it, unless the host [kept](Self::keep) it.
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

    /// Notes that a call into the plugin failed with `error`, or that the plugin's module didn't
    /// start, unless the instance is stopped already.
    pub fn note_error(&self, error: &PluginError) {
        self.note(StopReason::from(error));
    }

    /// Keeps the instance's stop, if it is stopped, after the instance is gone: one that didn't
    /// start, or that the host closed because it failed. The plugin counts as stopped until
    /// another instance of it [starts](Self::note_started) as `role`, or the host calls
    /// [`Logs::forget_stops`]. The stop of a [trial](Logs::on_trial) isn't kept.
    pub fn keep(&self, role: InstanceRole) {
        self.0.logs.keep_stop(self.0.number, role);
    }

    /// Notes that the instance started as `role`, which ends the stop kept for that role. The
    /// start of a [trial](Logs::on_trial) ends none.
    pub fn note_started(&self, role: InstanceRole) {
        self.0.logs.end_kept_stop(role);
    }

    /// Ends the instance's [trial](Logs::on_trial): from now on it is the plugin's own.
    pub fn end_trial(&self) {
        self.0.logs.end_trial();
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
        self.logs.drop_stop(self.number);
    }
}

#[cfg(test)]
mod tests;
