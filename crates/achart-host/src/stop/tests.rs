use achart_core::Timestamp;
use alloc::rc::Rc;
use alloc::string::{String, ToString as _};
use alloc::vec::Vec;

use super::{StopReason, Stopped};
use crate::{LogAuthor, Logs, PluginError};

const PLUGIN: &str = "ind.sma";

fn messages(logs: &Logs) -> Vec<String> {
    let lines = logs.take();
    assert!(lines.iter().all(|line| line.author == LogAuthor::Host));
    lines.into_iter().map(|line| line.message).collect()
}

#[test]
fn each_error_has_a_reason() {
    for (error, reason) in [
        (PluginError::OutOfFuel, StopReason::RanTooLong),
        (PluginError::DeadlineExceeded, StopReason::RanTooLong),
        (PluginError::OutOfMemory, StopReason::OutOfMemory),
        (PluginError::Trap("unreachable".into()), StopReason::Crashed),
        (PluginError::Abi("no answer".into()), StopReason::Crashed),
    ] {
        assert_eq!(StopReason::from(&error), reason, "{error}");
    }
    assert_eq!(StopReason::OutOfMemory.to_string(), "ran out of memory");
}

#[test]
fn a_stop_is_logged_once_and_holds_until_the_instance_runs_again() {
    let logs = Logs::new();
    logs.set_clock(Rc::new(|| Timestamp(5)));
    let record = logs.written_by(PLUGIN).stop_record();
    assert_eq!(logs.stopped(PLUGIN), None);

    record.note(StopReason::RanTooLong);
    record.note(StopReason::Crashed);
    let stopped = Stopped {
        reason: StopReason::RanTooLong,
        at: Some(Timestamp(5)),
    };
    assert_eq!(record.stopped(), Some(stopped));
    assert_eq!(logs.stopped(PLUGIN), Some(stopped));
    assert_eq!(logs.stopped("ind.other"), None);
    assert_eq!(messages(&logs), ["Stopped: ran too long"], "once");

    record.clear();
    assert_eq!(logs.stopped(PLUGIN), None);
    record.note(StopReason::Crashed);
    assert_eq!(messages(&logs), ["Stopped: crashed"], "a second stop");
}

#[test]
fn a_plugin_is_stopped_while_any_of_its_instances_is() {
    let logs = Logs::new();
    let plugin = logs.written_by(PLUGIN);
    let (first, second, running) = (
        plugin.stop_record(),
        plugin.stop_record(),
        plugin.stop_record(),
    );
    let reason = || logs.stopped(PLUGIN).map(|stopped| stopped.reason);
    first.note(StopReason::OutOfMemory);
    second.note(StopReason::Crashed);
    running.clear();
    assert_eq!(
        reason(),
        Some(StopReason::Crashed),
        "the one that stopped last"
    );

    let clone = second.clone();
    drop(second);
    assert_eq!(reason(), Some(StopReason::Crashed), "a clone keeps it");
    drop(clone);
    assert_eq!(reason(), Some(StopReason::OutOfMemory), "that one is gone");
    drop(first);
    assert_eq!(reason(), None);
}
