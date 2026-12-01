use achart_abi::{HostRequest, HostResponse, LogLevel};
use alloc::vec::Vec;

use super::{HostServices, LogLine, Logs, MAX_HOST_CALL_BYTES, MAX_LOG_LINES};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Limits, Plugin, PluginError, Region, Runtime, copy_in, copy_out};

/// A plugin whose host calls `HostServices` answers, and the log they write to.
fn plugin(fuel: u64) -> (TestPlugin<HostServices>, Logs) {
    let logs = Logs::new();
    let limits = Limits {
        fuel,
        memory_bytes: 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime
        .instantiate(&(), limits, HostServices::new(logs.clone()))
        .unwrap();
    (plugin, logs)
}

/// Makes the host call in `region`, and returns the host's answer.
fn ask(plugin: &mut TestPlugin<HostServices>, region: Region) -> Result<HostResponse, PluginError> {
    let results = plugin.call("ask_host", &[region.ptr.into(), region.len.into()])?;
    let [answer] = results[..] else {
        panic!("`ask_host` returns one value, got {results:?}");
    };
    let answer = copy_out(plugin, Region::unpack(answer))?;
    Ok(HostResponse::decode(&answer).unwrap())
}

/// Copies `request` into the plugin and makes the host call.
fn call(plugin: &mut TestPlugin<HostServices>, request: &[u8]) -> HostResponse {
    let region = copy_in(plugin, request).unwrap();
    ask(plugin, region).unwrap()
}

fn log(level: LogLevel, message: &str) -> Vec<u8> {
    HostRequest::Log { level, message }.encode().unwrap()
}

#[test]
fn a_log_line_reaches_the_nodes_log() {
    let (mut plugin, logs) = plugin(100);
    let request = log(LogLevel::Warn, "slow input");
    let region = copy_in(&mut plugin, &request).unwrap();
    assert_eq!(
        ask(&mut plugin, region),
        Ok(HostResponse::Done),
        "logging succeeds"
    );
    assert_eq!(
        logs.take(),
        [LogLine {
            level: LogLevel::Warn,
            message: "slow input".into(),
        }],
        "the line is in the log"
    );
    assert!(logs.take().is_empty(), "`take` empties the log");
    assert_eq!(logs.dropped(), 0, "no line was dropped");
    assert_eq!(
        plugin.freed.first(),
        Some(&region),
        "the host freed the request"
    );
}

#[test]
fn a_call_that_doesnt_decode_gets_an_error() {
    let (mut plugin, logs) = plugin(100);
    let answer = call(&mut plugin, &[0x93, 9, 0, 0xa0]);
    assert_eq!(
        answer,
        HostResponse::Error(
            "couldn't decode the host call: expected a host call: tag 0, with its fields at byte 0"
                .into()
        ),
        "an unknown kind of call is refused"
    );
    assert!(logs.take().is_empty(), "nothing was logged");
}

#[test]
fn a_call_outside_plugin_memory_gets_an_error() {
    let (mut plugin, _logs) = plugin(100);
    let region = Region {
        ptr: u32::MAX - 1,
        len: 4,
    };
    assert_eq!(
        ask(&mut plugin, region),
        Ok(HostResponse::Error(
            "4 bytes at 4294967294 are outside plugin memory".into()
        )),
        "the host doesn't read past the plugin's memory"
    );
    assert!(
        !plugin.freed.contains(&region),
        "a region it couldn't read isn't freed"
    );
}

#[test]
fn a_call_past_the_size_limit_is_freed_unread() {
    let (mut plugin, _logs) = plugin(100);
    let region = Region {
        ptr: 8,
        len: MAX_HOST_CALL_BYTES + 1,
    };
    assert_eq!(
        ask(&mut plugin, region),
        Ok(HostResponse::Error(
            "the host call is 65537 bytes, past the limit of 65536".into()
        )),
        "the call is too long"
    );
    assert_eq!(
        plugin.freed.first(),
        Some(&region),
        "the host still frees it"
    );
    // The test read the answer, which is far shorter than the call.
    assert!(
        plugin.largest_read < 100,
        "the host didn't read the call: {}",
        plugin.largest_read
    );
}

#[test]
fn a_call_at_the_size_limit_is_read() {
    let (mut plugin, _logs) = plugin(100);
    let region = Region {
        ptr: 0,
        len: MAX_HOST_CALL_BYTES,
    };
    // The plugin's memory is all zeros, which isn't a host call.
    let Ok(HostResponse::Error(message)) = ask(&mut plugin, region) else {
        panic!("zeros don't decode");
    };
    assert!(
        message.starts_with("couldn't decode the host call"),
        "the host read the call: {message}"
    );
}

#[test]
fn a_plugin_out_of_fuel_in_free_stops_the_call() {
    // `ask_host` uses the only fuel, so `free` runs out.
    let (mut plugin, logs) = plugin(100);
    let region = copy_in(&mut plugin, &log(LogLevel::Info, "hi")).unwrap();
    plugin.set_fuel(1).unwrap();
    assert_eq!(
        ask(&mut plugin, region),
        Err(PluginError::OutOfFuel),
        "a trap isn't an answer"
    );
    assert!(logs.take().is_empty(), "the call didn't happen");
}

#[test]
fn an_answer_that_doesnt_fit_in_the_plugin_stops_the_call() {
    let (mut plugin, logs) = plugin(100);
    let region = copy_in(&mut plugin, &log(LogLevel::Info, "hi")).unwrap();
    plugin.memory_full = true;
    assert_eq!(
        plugin.call("ask_host", &[region.ptr.into(), region.len.into()]),
        Err(PluginError::Abi("`alloc` has no room for 2 bytes".into())),
        "the host can't place its answer"
    );
    assert_eq!(
        logs.take().len(),
        1,
        "the line was logged before the answer"
    );
}

#[test]
fn the_log_keeps_its_newest_lines() {
    let logs = Logs::new();
    let shared = logs.clone();
    for line in 0..=MAX_LOG_LINES {
        shared.push(LogLevel::Debug, &alloc::format!("line {line}"));
    }
    let lines = logs.take();
    assert_eq!(lines.len(), MAX_LOG_LINES, "the log is full");
    assert_eq!(lines[0].message, "line 1", "line 0 was dropped");
    assert_eq!(logs.dropped(), 1, "and counted");
}
