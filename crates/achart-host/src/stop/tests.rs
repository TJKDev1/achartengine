use achart_core::{NodeId, Timestamp};
use alloc::rc::Rc;
use alloc::string::{String, ToString as _};
use alloc::vec::Vec;

use super::{StopReason, StopRecord, StopSlot, Stopped, Trial};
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

/// Drops an instance that stopped for `reason`, with its stop kept for `slot`.
fn close(logs: &Logs, slot: StopSlot, reason: StopReason) {
    let record = logs.written_by(PLUGIN).stop_record();
    record.note(reason);
    record.keep(slot);
}

fn start(logs: &Logs, slot: StopSlot) -> StopRecord {
    let record = logs.written_by(PLUGIN).stop_record();
    record.take_place(slot);
    record
}

#[test]
fn a_kept_stop_holds_until_its_place_is_taken_again() {
    let logs = Logs::new();
    close(&logs, StopSlot::Catalog, StopReason::RanTooLong);
    close(&logs, StopSlot::Catalog, StopReason::Crashed);
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "it outlives both");
    let _node = start(&logs, StopSlot::Node(NodeId::from_index(1)));
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "another place");
    let other = logs.written_by("ind.other").stop_record();
    other.take_place(StopSlot::Catalog);
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "another plugin");
    let _catalog = start(&logs, StopSlot::Catalog);
    assert_eq!(reason(&logs), None, "the newer took the older one's place");

    let running = logs.written_by(PLUGIN).stop_record();
    running.keep(StopSlot::Quotes);
    drop(running);
    assert_eq!(reason(&logs), None, "it wasn't stopped");
    close(&logs, StopSlot::Quotes, StopReason::Crashed);
    let running = logs.written_by(PLUGIN).stop_record();
    running.keep(StopSlot::Quotes);
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "the older stays");
}

#[test]
fn forgetting_a_plugins_stops_leaves_those_of_its_instances_and_of_others() {
    let logs = Logs::new();
    let other = logs.written_by("ind.other").stop_record();
    other.note(StopReason::Crashed);
    other.keep(StopSlot::NewNode);
    drop(other);
    let live = logs.written_by(PLUGIN).stop_record();
    live.note(StopReason::OutOfMemory);
    close(
        &logs,
        StopSlot::Node(NodeId::from_index(1)),
        StopReason::Crashed,
    );

    let node = StopSlot::Node(NodeId::from_index(1));
    logs.retain_stops(|plugin, slot| (plugin, slot) == (PLUGIN, node));
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "it was to stay");
    assert!(logs.stopped("ind.other").is_none(), "it wasn't");
    let other = logs.written_by("ind.other").stop_record();
    other.note(StopReason::Crashed);
    other.keep(node);

    logs.forget_stops(PLUGIN);
    assert_eq!(reason(&logs), Some(StopReason::OutOfMemory), "it still is");
    drop(live);
    assert_eq!(reason(&logs), None);
    assert!(logs.stopped("ind.other").is_some());

    close(
        &logs,
        StopSlot::Node(NodeId::from_index(1)),
        StopReason::Crashed,
    );
    logs.forget_plugin(PLUGIN);
    assert_eq!(reason(&logs), None);
    assert!(logs.plugin_lines(PLUGIN).is_empty());
}

#[test]
fn a_trials_stop_says_what_stopped_and_doesnt_count_for_the_plugin() {
    let logs = Logs::new();
    close(
        &logs,
        StopSlot::Node(NodeId::from_index(1)),
        StopReason::RanTooLong,
    );
    let _before = messages(&logs);
    let on_trial = |trial| logs.written_by(PLUGIN).on_trial(trial).stop_record();

    let check = on_trial(Trial::Check);
    check.take_place(StopSlot::Node(NodeId::from_index(1)));
    assert_eq!(
        reason(&logs),
        Some(StopReason::RanTooLong),
        "it takes no place"
    );
    check.note(StopReason::OutOfMemory);
    check.keep(StopSlot::Node(NodeId::from_index(1)));
    assert!(check.stopped().is_some(), "its own record knows");
    assert_eq!(
        reason(&logs),
        Some(StopReason::RanTooLong),
        "a trial's isn't kept"
    );
    drop(check);
    assert_eq!(reason(&logs), Some(StopReason::RanTooLong), "still there");
    on_trial(Trial::Start).note(StopReason::Crashed);
    let build = on_trial(Trial::NewBuild);
    build.note(StopReason::Crashed);
    assert_eq!(reason(&logs), Some(StopReason::RanTooLong), "the old one's");
    assert_eq!(
        messages(&logs),
        [
            "Stopped in a check: ran out of memory",
            "Stopped as it started: crashed",
            "The new build stopped: crashed",
        ]
    );

    build.end_trial();
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "it is the plugin");
    build.clear();
    build.note(StopReason::RanTooLong);
    assert_eq!(messages(&logs), ["Stopped: ran too long"]);
}

fn places(logs: &Logs) -> Vec<(String, StopSlot, StopReason)> {
    let stops = logs.stops().into_iter();
    stops
        .map(|stop| (stop.plugin, stop.slot, stop.stopped.reason))
        .collect()
}

#[test]
fn a_place_of_one_instance_is_taken_from_every_plugin() {
    let node = |index| StopSlot::Node(NodeId::from_index(index));
    for (slot, single) in [
        (StopSlot::Shell, true),
        (node(1), true),
        (StopSlot::Feed(1), true),
        (StopSlot::NewNode, false),
        (StopSlot::Series, false),
        (StopSlot::Tool, false),
        (StopSlot::Catalog, false),
        (StopSlot::Quotes, false),
        (StopSlot::Palette, false),
    ] {
        let logs = Logs::new();
        close(&logs, slot, StopReason::Crashed);
        close(&logs, node(2), StopReason::Crashed);
        let other = logs.written_by("ind.other").on_trial(Trial::Start);
        let other = other.stop_record();
        other.take_place(slot);
        assert_eq!(places(&logs).len(), 2, "{slot:?}: a trial ends none");
        other.end_trial();
        other.take_place(slot);
        let left = usize::from(!single);
        assert_eq!(places(&logs).len(), 1 + left, "{slot:?}: it runs there");

        // One that stops there and is kept takes the place as well.
        close(&logs, slot, StopReason::Crashed);
        other.note(StopReason::OutOfMemory);
        other.keep(slot);
        assert_eq!(places(&logs).len(), 2 + left, "{slot:?}: it is kept there");
    }
}

#[test]
fn ending_a_kept_stop_takes_no_place() {
    let logs = Logs::new();
    close(&logs, StopSlot::NewNode, StopReason::Crashed);
    let node = StopSlot::Node(NodeId::from_index(1));
    let record = start(&logs, node);
    record.end_kept(StopSlot::NewNode);
    assert_eq!(places(&logs), [], "it runs, so a new node can");
    record.note(StopReason::RanTooLong);
    let stopped = (PLUGIN.into(), node, StopReason::RanTooLong);
    assert_eq!(places(&logs), [stopped], "it is still the node");
}

#[test]
fn the_stops_name_each_instances_plugin_place_and_reason_in_the_order_they_stopped() {
    let logs = Logs::new();
    logs.set_clock(Rc::new(|| Timestamp(7)));
    assert!(logs.stops().is_empty());
    let node = NodeId::from_index(1);
    let catalog = start(&logs, StopSlot::Catalog);
    // The host names a node that the graph put in place, and then gives it the place.
    let writer = logs.written_by("ind.other");
    let running = writer.stop_record();
    writer.name_node(node);
    running.take_place(StopSlot::Node(node));
    // A node that isn't the desktop host's has only the name.
    let writer = logs.written_by(PLUGIN);
    let named = writer.stop_record();
    writer.name_node(NodeId::from_index(2));
    let writer = logs.written_by(PLUGIN);
    let feed = writer.stop_record();
    writer.name_feed(2);
    catalog.note(StopReason::RanTooLong);
    named.note(StopReason::Crashed);
    feed.note(StopReason::RanTooLong);
    running.note(StopReason::OutOfMemory);
    close(&logs, StopSlot::Quotes, StopReason::Crashed);
    assert_eq!(
        places(&logs),
        [
            (PLUGIN.into(), StopSlot::Catalog, StopReason::RanTooLong),
            (
                PLUGIN.into(),
                StopSlot::Node(NodeId::from_index(2)),
                StopReason::Crashed
            ),
            (PLUGIN.into(), StopSlot::Feed(2), StopReason::RanTooLong),
            (
                "ind.other".into(),
                StopSlot::Node(node),
                StopReason::OutOfMemory
            ),
            (PLUGIN.into(), StopSlot::Quotes, StopReason::Crashed),
        ]
    );
    let at = Some(Timestamp(7));
    assert!(logs.stops().iter().all(|stop| stop.stopped.at == at));
}

#[test]
fn an_instance_of_no_plugin_a_trial_and_one_without_a_place_arent_listed() {
    let logs = Logs::new();
    let of_no_plugin = logs.stop_record();
    of_no_plugin.take_place(StopSlot::Catalog);
    of_no_plugin.note(StopReason::Crashed);
    assert_eq!(places(&logs), [], "no plugin");
    let check = logs.written_by(PLUGIN).on_trial(Trial::Check).stop_record();
    check.take_place(StopSlot::Catalog);
    check.note(StopReason::Crashed);
    assert_eq!(places(&logs), [], "a trial");
    let unplaced = logs.written_by(PLUGIN).stop_record();
    unplaced.note(StopReason::Crashed);
    assert_eq!(places(&logs), [], "no place");
    assert_eq!(reason(&logs), Some(StopReason::Crashed), "but it counts");
}

#[test]
fn a_stop_leaves_the_list_when_its_instance_runs_again_or_is_gone() {
    let logs = Logs::new();
    let catalog = start(&logs, StopSlot::Catalog);
    let quotes = start(&logs, StopSlot::Quotes);
    catalog.note(StopReason::Crashed);
    quotes.note(StopReason::Crashed);
    close(&logs, StopSlot::Palette, StopReason::Crashed);
    let slots = || -> Vec<StopSlot> { logs.stops().iter().map(|stop| stop.slot).collect() };
    let all = [StopSlot::Catalog, StopSlot::Quotes, StopSlot::Palette];
    assert_eq!(slots(), all, "stopped");
    catalog.clear();
    assert_eq!(slots(), all[1..], "it runs again");
    drop(quotes);
    assert_eq!(slots(), all[2..], "it is gone");
    logs.forget_plugin(PLUGIN);
    assert_eq!(slots(), [], "the plugin is gone");
}

#[test]
fn a_trial_that_takes_its_place_keeps_the_place_it_started_for() {
    let logs = Logs::new();
    let build = logs.written_by(PLUGIN).on_trial(Trial::NewBuild);
    let build = build.stop_record();
    build.take_place(StopSlot::Series);
    build.note(StopReason::Crashed);
    assert!(logs.stops().is_empty(), "it is on trial");
    build.end_trial();
    assert_eq!(
        places(&logs),
        [(PLUGIN.into(), StopSlot::Series, StopReason::Crashed)]
    );
}

#[test]
fn the_app_hears_once_of_each_change_to_the_stops() {
    let logs = Logs::new();
    assert!(!logs.take_stops_changed(), "none yet");
    let first = start(&logs, StopSlot::Shell);
    assert!(!logs.take_stops_changed(), "it runs");
    first.note(StopReason::Crashed);
    assert!(logs.take_stops_changed(), "it stopped");
    assert!(!logs.take_stops_changed(), "once");
    first.note(StopReason::RanTooLong);
    assert!(!logs.take_stops_changed(), "it was stopped already");

    // Without a clock the two stops look the same.
    let before = logs.stops();
    drop(first);
    let second = start(&logs, StopSlot::Shell);
    second.note(StopReason::Crashed);
    assert_eq!(logs.stops(), before);
    assert!(logs.take_stops_changed(), "another instance stopped");

    let check = logs.written_by(PLUGIN).on_trial(Trial::Check).stop_record();
    check.note(StopReason::Crashed);
    assert!(!logs.take_stops_changed(), "a trial's isn't listed");
    second.clear();
    assert!(logs.clone().take_stops_changed(), "it runs again");
    assert!(!logs.take_stops_changed(), "clones share what was seen");
}
