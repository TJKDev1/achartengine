use achart_core::Timestamp;
use alloc::rc::Rc;
use alloc::string::{String, ToString as _};
use alloc::vec::Vec;

use super::{InstanceRole, StopReason, StopRecord, Stopped, Trial};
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
    let reason = || reason(&logs);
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

/// The reason the plugin counts as stopped for, if it does.
fn reason(logs: &Logs) -> Option<StopReason> {
    logs.stopped(PLUGIN).map(|stopped| stopped.reason)
}

/// Drops an instance that stopped for `reason` as `role`, with its stop kept.
fn close(logs: &Logs, role: InstanceRole, reason: StopReason) {
    let record = logs.written_by(PLUGIN).stop_record();
    record.note(reason);
    record.keep(role);
}

fn start(logs: &Logs, role: InstanceRole) -> StopRecord {
    let record = logs.written_by(PLUGIN).stop_record();
    record.note_started(role);
    record
}

#[test]
fn a_kept_stop_holds_until_the_plugin_starts_that_role_again() {
    let logs = Logs::new();
    close(&logs, InstanceRole::Catalog, StopReason::RanTooLong);
    close(&logs, InstanceRole::Catalog, StopReason::Crashed);
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "it outlives both");
    let _node = start(&logs, InstanceRole::Node);
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "another role");
    let other = logs.written_by("ind.other").stop_record();
    other.note_started(InstanceRole::Catalog);
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "another plugin");
    let _catalog = start(&logs, InstanceRole::Catalog);
    assert_eq!(reason(&logs), None, "the newer took the older one's place");

    let running = logs.written_by(PLUGIN).stop_record();
    running.keep(InstanceRole::Quotes);
    drop(running);
    assert_eq!(reason(&logs), None, "it wasn't stopped");
}

#[test]
fn forgetting_a_plugins_stops_leaves_those_of_its_instances_and_of_others() {
    let logs = Logs::new();
    let other = logs.written_by("ind.other").stop_record();
    other.note(StopReason::Crashed);
    other.keep(InstanceRole::Node);
    let live = logs.written_by(PLUGIN).stop_record();
    live.note(StopReason::OutOfMemory);
    close(&logs, InstanceRole::Node, StopReason::Crashed);

    logs.forget_stops(PLUGIN);
    assert_eq!(reason(&logs), Some(StopReason::OutOfMemory), "it still is");
    drop(live);
    assert_eq!(reason(&logs), None);
    assert!(logs.stopped("ind.other").is_some());

    close(&logs, InstanceRole::Node, StopReason::Crashed);
    logs.forget_plugin(PLUGIN);
    assert_eq!(reason(&logs), None);
    assert!(logs.plugin_lines(PLUGIN).is_empty());
}

#[test]
fn a_trials_stop_says_what_stopped_and_doesnt_count_for_the_plugin() {
    let logs = Logs::new();
    close(&logs, InstanceRole::Node, StopReason::RanTooLong);
    let _before = messages(&logs);
    let on_trial = |trial| logs.written_by(PLUGIN).on_trial(trial).stop_record();

    let check = on_trial(Trial::Check);
    check.note_started(InstanceRole::Node);
    assert_eq!(
        reason(&logs),
        Some(StopReason::RanTooLong),
        "its start ends no kept stop"
    );
    check.note(StopReason::OutOfMemory);
    check.keep(InstanceRole::Node);
    assert!(check.stopped().is_some(), "its own record knows");
    drop(check);
    let build = on_trial(Trial::NewBuild);
    build.note(StopReason::Crashed);
    assert_eq!(reason(&logs), Some(StopReason::RanTooLong), "the old one's");
    assert_eq!(
        messages(&logs),
        [
            "Stopped in a check: ran out of memory",
            "The new build stopped: crashed",
        ]
    );

    build.end_trial();
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "it is the plugin");
    build.clear();
    build.note(StopReason::RanTooLong);
    assert_eq!(messages(&logs), ["Stopped: ran too long"]);
}
