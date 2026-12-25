use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{ErrorKind, HostError, HostRequest, HostResponse, LogLevel};
use achart_core::{Licence, LicenceRule, Timestamp};
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use super::{
    HostServices, LogAuthor, LogLine, Logs, MAX_HOST_CALL_BYTES, MAX_HOST_LOG_LINES, MAX_LOG_BYTES,
    MAX_LOG_LINES, MAX_PLUGIN_LOG_BYTES, MAX_PLUGIN_LOG_LINES,
};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Grants, Limits, Plugin, PluginError, Region, Runtime, Trial, copy_in, copy_out};

fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

/// A plugin whose host calls `HostServices` answers, and the log they write to.
fn plugin(fuel: u64) -> (TestPlugin<HostServices>, Logs) {
    let logs = Logs::new();
    let limits = Limits {
        fuel,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime
        .instantiate(
            &(),
            limits,
            HostServices::new(logs.clone(), Grants::default()),
        )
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

/// How many times the plugin's `free` got `region`. Reading the host's answer frees the
/// answer too, so tests count the request's region alone.
fn times_freed(plugin: &TestPlugin<HostServices>, region: Region) -> usize {
    plugin
        .freed
        .iter()
        .filter(|freed| **freed == region)
        .count()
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
            step: None,
            written_at: None,
            author: LogAuthor::Plugin,
            trial: None,
            source: None,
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
    assert_eq!(
        call(&mut plugin, &[0x93, 63, 0, 0xa0]),
        refused(ErrorKind::UnknownCall, "there's no host call with tag 63"),
        "an unknown kind of call is refused as unknown"
    );
    assert_eq!(
        call(&mut plugin, &[0x93, 0, 9, 0xa0]),
        refused(
            ErrorKind::Malformed,
            "couldn't decode the host call: expected a log level: 0 to 4 at byte 2"
        ),
        "a known call that doesn't decode is malformed"
    );
    assert!(logs.take().is_empty(), "nothing was logged");
}

#[test]
fn logging_needs_no_permission() {
    // `plugin` grants nothing.
    let (mut plugin, logs) = plugin(100);
    assert_eq!(
        call(&mut plugin, &log(LogLevel::Info, "hi")),
        HostResponse::Done
    );
    assert_eq!(logs.take().len(), 1);
}

#[test]
fn a_call_outside_plugin_memory_gets_an_error_and_isnt_freed() {
    let cases = [
        (
            Region {
                ptr: u32::MAX - 1,
                len: 4,
            },
            "4 bytes at 4294967294 are outside plugin memory",
        ),
        // Also past the size limit: the host must not pass it to `free`, which could trap.
        (
            Region {
                ptr: 1,
                len: u32::MAX,
            },
            "4294967295 bytes at 1 are outside plugin memory",
        ),
    ];
    for (region, message) in cases {
        let (mut plugin, _logs) = plugin(100);
        assert_eq!(
            ask(&mut plugin, region),
            Ok(refused(ErrorKind::Malformed, message)),
            "the host doesn't read past the plugin's memory: {region:?}"
        );
        assert_eq!(
            times_freed(&plugin, region),
            0,
            "a region outside plugin memory isn't freed: {region:?}"
        );
    }
}

#[test]
fn an_empty_call_gets_an_error_and_isnt_freed() {
    for ptr in [8, u32::MAX] {
        let (mut plugin, _logs) = plugin(100);
        let region = Region { ptr, len: 0 };
        assert_eq!(
            ask(&mut plugin, region),
            Ok(refused(ErrorKind::Malformed, "the host call is empty")),
            "nothing to decode at {ptr}"
        );
        assert_eq!(
            times_freed(&plugin, region),
            0,
            "an empty call isn't a buffer from `alloc`, so it isn't freed: {region:?}"
        );
    }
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
        Ok(refused(
            ErrorKind::TooLarge,
            "the host call is 65537 bytes, past the limit of 65536"
        )),
        "the call is too long"
    );
    assert_eq!(times_freed(&plugin, region), 1, "the host still frees it");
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
    let Ok(HostResponse::Error(HostError {
        kind: ErrorKind::Malformed,
        message,
    })) = ask(&mut plugin, region)
    else {
        panic!("zeros don't decode");
    };
    assert!(
        message.starts_with("couldn't decode the host call"),
        "the host read the call: {message}"
    );
    assert_eq!(times_freed(&plugin, region), 1, "and freed it");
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
        Err(PluginError::OutOfMemory),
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
        shared.push(
            LogLevel::Debug,
            &alloc::format!("line {line}"),
            LogAuthor::Plugin,
            None,
        );
    }
    let lines = logs.take();
    assert_eq!(lines.len(), MAX_LOG_LINES, "the log is full");
    assert_eq!(lines[0].message, "line 1", "line 0 was dropped");
    assert_eq!(logs.dropped(), 1, "and counted");
}

#[test]
fn the_log_keeps_its_newest_bytes() {
    let logs = Logs::new();
    let half = "a".repeat(MAX_LOG_BYTES / 2);
    logs.push(LogLevel::Info, &half, LogAuthor::Plugin, None);
    logs.push(LogLevel::Info, &half, LogAuthor::Plugin, None);
    assert_eq!(logs.dropped(), 0, "two halves fill the log exactly");
    logs.push(LogLevel::Info, "b", LogAuthor::Plugin, None);
    assert_eq!(
        logs.dropped(),
        1,
        "one more byte drops the oldest line, and only it"
    );
    // The log now holds half the cap and one byte, so another half drops the older half.
    logs.push(LogLevel::Info, &half, LogAuthor::Plugin, None);
    assert_eq!(
        logs.dropped(),
        2,
        "the dropped line's bytes were given back"
    );
    let lines = logs.take();
    let messages: Vec<&str> = lines.iter().map(|line| line.message.as_str()).collect();
    assert_eq!(messages, ["b", half.as_str()], "the newest lines are kept");

    let full = "c".repeat(MAX_LOG_BYTES);
    logs.push(LogLevel::Info, &full, LogAuthor::Plugin, None);
    assert_eq!(logs.dropped(), 2, "`take` frees the log's bytes");
    assert_eq!(logs.take().len(), 1, "a line of exactly the cap is kept");
}

#[test]
fn a_line_longer_than_the_byte_cap_is_dropped_whole() {
    let logs = Logs::new();
    logs.push(LogLevel::Info, "earlier", LogAuthor::Plugin, None);
    logs.push(
        LogLevel::Info,
        &"a".repeat(MAX_LOG_BYTES + 1),
        LogAuthor::Plugin,
        None,
    );
    assert_eq!(logs.dropped(), 1, "the long line is counted as dropped");
    assert_eq!(
        logs.take(),
        [LogLine {
            level: LogLevel::Info,
            message: "earlier".into(),
            step: None,
            written_at: None,
            author: LogAuthor::Plugin,
            trial: None,
            source: None,
        }],
        "the long line didn't push out the earlier one"
    );
}

#[test]
fn the_byte_cap_counts_the_message_after_replacing_characters() {
    // Each NUL becomes U+FFFD, three bytes, so the message grows past the cap.
    let logs = Logs::new();
    logs.push(
        LogLevel::Info,
        &"\0".repeat(MAX_LOG_BYTES / 3 + 1),
        LogAuthor::Plugin,
        None,
    );
    assert_eq!(logs.dropped(), 1, "the replaced message is too long");
    assert!(logs.take().is_empty(), "and isn't kept");
}

#[test]
fn control_and_bidi_characters_are_replaced() {
    let logs = Logs::new();
    let cases = [
        ("\x1b[2J", "\u{FFFD}[2J"),
        ("a\rb\nc\td\0", "a\u{FFFD}b\u{FFFD}c\u{FFFD}d\u{FFFD}"),
        ("\x7f\u{85}", "\u{FFFD}\u{FFFD}"),
        (
            "\u{202A}\u{202E}\u{2066}\u{2069}",
            "\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}",
        ),
        (
            "one\u{2028}Stopped: crashed\u{2029}",
            "one\u{FFFD}Stopped: crashed\u{FFFD}",
        ),
        // Just outside the ranges, and ordinary text.
        (
            "\u{2027}\u{202F}\u{2065}\u{206A} é ✓",
            "\u{2027}\u{202F}\u{2065}\u{206A} é ✓",
        ),
    ];
    for (message, shown) in cases {
        logs.push(LogLevel::Info, message, LogAuthor::Plugin, None);
        let lines = logs.take();
        let Some(line) = lines.first() else {
            panic!("{message:?} wasn't logged");
        };
        assert_eq!(line.message, shown, "{message:?}");
    }
}

#[test]
fn the_services_and_the_node_share_one_read_licence() {
    let services = HostServices::new(Logs::new(), Grants::default());
    let given_to_the_node = services.link();
    assert_eq!(
        services.link().read_licence().get(),
        None,
        "outside an update"
    );
    let licence = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    given_to_the_node.read_licence().set(Some(licence));
    assert_eq!(services.link().read_licence().get(), Some(licence));
}

#[test]
fn the_services_keep_their_grants() {
    let manifest = Manifest {
        id: "test.storage".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![Permission::Storage],
        ..Manifest::BLANK
    };
    let grants = Grants::new(&manifest, &[Permission::Storage]);
    let services = HostServices::new(Logs::new(), grants.clone());
    assert_eq!(services.grants(), &grants);
    assert!(services.grants().allows(&Permission::Storage));
}

#[test]
fn services_show_whether_they_measure_without_showing_how() {
    struct Nothing;
    impl achart_draw::text::Measure for Nothing {
        fn measure(&self, _run: &achart_draw::text::Run<'_>) -> achart_draw::text::Metrics {
            achart_draw::text::Metrics::default()
        }
    }
    let services = HostServices::new(Logs::new(), Grants::default());
    assert!(alloc::format!("{services:?}").contains("measure: None"));
    let measuring = services.with_measure(Rc::new(Nothing));
    assert!(alloc::format!("{measuring:?}").contains("measure: Some(Measurer)"));
}

#[test]
fn log_lines_carry_the_links_step_time_and_restore_it_on_drop() {
    let logs = Logs::new();
    let services_a = HostServices::new(logs.clone(), Grants::default());
    let link_a = services_a.link();
    let services_b = HostServices::new(logs.clone(), Grants::default());
    let limits = Limits {
        fuel: 100,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin_a = TestRuntime.instantiate(&(), limits, services_a).unwrap();
    let mut plugin_b = TestRuntime.instantiate(&(), limits, services_b).unwrap();

    call(&mut plugin_a, &log(LogLevel::Info, "before"));
    {
        let _outer = link_a.enter_step(Timestamp(10));
        call(&mut plugin_a, &log(LogLevel::Info, "outer-1"));
        // Another instance sharing `logs` has its own link, so its log carries no step.
        call(&mut plugin_b, &log(LogLevel::Info, "other"));
        {
            let _inner = link_a.enter_step(Timestamp(20));
            call(&mut plugin_a, &log(LogLevel::Info, "inner"));
        }
        call(&mut plugin_a, &log(LogLevel::Info, "outer-2"));
    }
    call(&mut plugin_a, &log(LogLevel::Info, "after"));

    let entry = |message: &str, step| LogLine {
        level: LogLevel::Info,
        message: message.into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    };
    assert_eq!(
        logs.take(),
        [
            entry("before", None),
            entry("outer-1", Some(Timestamp(10))),
            entry("other", None),
            entry("inner", Some(Timestamp(20))),
            entry("outer-2", Some(Timestamp(10))),
            entry("after", None),
        ]
    );
}

#[test]
fn a_log_from_a_source_names_it_in_each_line() {
    let logs = Logs::new();
    let node = achart_core::NodeId::from_index(3);
    let written = logs.written_by("ind.sma");
    written.push(LogLevel::Info, "before its id", LogAuthor::Plugin, None);
    written.clone().name_node(node);
    written.push(LogLevel::Info, "tagged", LogAuthor::Plugin, None);
    logs.name_node(node);
    logs.push(LogLevel::Info, "untagged", LogAuthor::Plugin, None);
    written.write(LogLevel::Error, "by the host");
    let sources: Vec<_> = logs.take().into_iter().map(|line| line.source).collect();
    assert_eq!(
        sources,
        [
            Some(crate::LogSource {
                plugin: "ind.sma".into(),
                node: None,
                feed: None,
            }),
            Some(crate::LogSource {
                plugin: "ind.sma".into(),
                node: Some(node),
                feed: None,
            }),
            None,
            Some(crate::LogSource {
                plugin: "ind.sma".into(),
                node: Some(node),
                feed: None,
            }),
        ],
        "each line names its plugin, and its node once a clone named it"
    );
}

#[test]
fn a_log_names_the_price_feed_it_was_told() {
    let logs = Logs::new();
    logs.name_feed(1);
    let written = logs.written_by("ind.feed");
    written.clone().name_feed(7);
    written.write(LogLevel::Info, "tagged");
    let sources: Vec<_> = logs.take().into_iter().map(|line| line.source).collect();
    let source = crate::LogSource {
        plugin: "ind.feed".into(),
        node: None,
        feed: Some(7),
    };
    assert_eq!(sources, [Some(source)]);
}

#[test]
fn the_history_numbers_lines_and_survives_a_take() {
    let logs = Logs::new();
    logs.push(LogLevel::Info, "before", LogAuthor::Plugin, None);
    assert_eq!(logs.history_after(0), None, "no history until asked");
    logs.keep_history();
    for message in ["one", "two", "three"] {
        logs.push(LogLevel::Info, message, LogAuthor::Plugin, None);
    }
    let _taken = logs.take();
    let page = logs.history_after(1).unwrap();
    let read: Vec<_> = page
        .lines
        .iter()
        .map(|line| (line.number, line.line.message.as_str()))
        .collect();
    assert_eq!(read, [(2, "two"), (3, "three")], "the lines after 1");
    assert_eq!(page.dropped, 0, "nothing dropped");
    assert_eq!(page.newest, 3, "three lines written");
    logs.keep_history();
    assert_eq!(
        logs.history_after(0).unwrap().lines.len(),
        3,
        "asking again keeps the history"
    );
    logs.drop_history();
    assert_eq!(logs.history_after(0), None, "dropped");
}

#[test]
fn the_history_keeps_the_newest_lines_and_counts_the_dropped() {
    let logs = Logs::new();
    logs.keep_history();
    for _ in 0..MAX_LOG_LINES + 5 {
        logs.push(LogLevel::Info, "x", LogAuthor::Plugin, None);
    }
    let page = logs.history_after(2).unwrap();
    assert_eq!(page.lines.len(), MAX_LOG_LINES, "at most MAX_LOG_LINES");
    assert_eq!(
        page.lines.first().map(|line| line.number),
        Some(6),
        "the oldest kept"
    );
    assert_eq!(page.dropped, 3, "lines 3 to 5 went before they were read");
    assert_eq!(
        logs.history_after(1_000_000).unwrap(),
        crate::HistoryPage {
            newest: MAX_LOG_LINES as u64 + 5,
            ..crate::HistoryPage::default()
        },
        "nothing after the newest"
    );

    let big = "y".repeat(MAX_LOG_BYTES / 2 + 1);
    logs.push(LogLevel::Info, &big, LogAuthor::Plugin, None);
    logs.push(LogLevel::Info, &big, LogAuthor::Plugin, None);
    let page = logs.history_after(0).unwrap();
    assert_eq!(page.lines.len(), 1, "two halves don't fit in MAX_LOG_BYTES");
    assert_eq!(
        page.lines.first().map(|line| line.number),
        Some(MAX_LOG_LINES as u64 + 7),
        "the newest is kept"
    );
    // The bytes of the line that went are counted out, so a line that brings the history to
    // exactly MAX_LOG_BYTES still fits beside the second.
    let rest = "z".repeat(MAX_LOG_BYTES - big.len());
    logs.push(LogLevel::Info, &rest, LogAuthor::Plugin, None);
    let kept: Vec<usize> = logs
        .history_after(MAX_LOG_LINES as u64 + 6)
        .unwrap()
        .lines
        .iter()
        .map(|line| line.line.message.len())
        .collect();
    assert_eq!(
        kept,
        [big.len(), rest.len()],
        "the second long line and the one that fills the history"
    );
}

#[test]
fn a_history_without_lines_has_dropped_none() {
    let logs = Logs::new();
    logs.keep_history();
    let empty = crate::HistoryPage {
        lines: Vec::new(),
        dropped: 0,
        newest: 0,
    };
    assert_eq!(logs.history_after(0), Some(empty.clone()));
    let too_long = "x".repeat(MAX_LOG_BYTES + 1);
    logs.push(LogLevel::Info, &too_long, LogAuthor::Plugin, None);
    assert_eq!(logs.history_after(0), Some(empty), "it gets no number");
}

#[test]
fn only_the_hosts_own_lines_count_as_the_hosts() {
    let logs = Logs::new();
    let written = logs.written_by("ind.sma");
    let services = HostServices::new(written.clone(), Grants::default());
    let limits = Limits {
        fuel: 100,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    call(&mut plugin, &log(LogLevel::Error, "Stopped: crashed"));
    written.write_plugin_text(LogLevel::Error, "Stopped: crashed");
    written.write(LogLevel::Error, "Stopped: crashed");

    let authors: Vec<_> = logs.take().into_iter().map(|line| line.author).collect();
    assert_eq!(
        authors,
        [LogAuthor::Plugin, LogAuthor::Plugin, LogAuthor::Host]
    );
}

#[test]
fn a_line_has_the_time_of_the_logs_clock() {
    let logs = Logs::new();
    logs.write(LogLevel::Info, "before the clock");
    let now = Rc::new(Cell::new(7));
    let clock = Rc::clone(&now);
    logs.set_clock(Rc::new(move || Timestamp(clock.get())));
    let written = logs.written_by("ind.sma");
    written.push(
        LogLevel::Info,
        "step",
        LogAuthor::Plugin,
        Some(Timestamp(3)),
    );
    now.set(9);
    written.write(LogLevel::Info, "later");

    let times: Vec<_> = logs
        .take()
        .into_iter()
        .map(|line| (line.written_at, line.step))
        .collect();
    assert_eq!(
        times,
        [
            (None, None),
            (Some(Timestamp(7)), Some(Timestamp(3))),
            (Some(Timestamp(9)), None),
        ]
    );
}

#[test]
fn a_logs_debug_text_says_whether_it_has_a_clock() {
    let logs = Logs::new();
    assert!(alloc::format!("{logs:?}").contains("AppClock(false)"));
    logs.set_clock(Rc::new(|| Timestamp(0)));
    assert!(alloc::format!("{logs:?}").contains("AppClock(true)"));
}

#[test]
fn a_plugins_lines_have_numbers_that_rise_and_the_newest_ones_changes_with_each() {
    let logs = Logs::new();
    assert_eq!(logs.newest_plugin_line("ind.a"), None);
    let (a, b) = (logs.written_by("ind.a"), logs.written_by("ind.b"));
    a.write_plugin_text(LogLevel::Info, "one");
    b.write_plugin_text(LogLevel::Info, "other");
    a.write(LogLevel::Error, "two");
    let numbers = || {
        let lines = logs.numbered_plugin_lines("ind.a").into_iter();
        lines.map(|line| line.number).collect::<Vec<_>>()
    };
    assert_eq!(numbers(), [1, 3]);
    assert_eq!(logs.newest_plugin_line("ind.a"), Some(3), "the host's");
    assert_eq!(logs.newest_plugin_line("ind.b"), Some(2));
    a.write_plugin_text(LogLevel::Info, "three");
    assert_eq!(logs.newest_plugin_line("ind.a"), Some(4), "the plugin's");
    logs.forget_plugin("ind.a");
    assert_eq!(logs.newest_plugin_line("ind.a"), None);
}

/// The messages [`Logs::plugin_lines`] keeps of `plugin`.
fn kept(logs: &Logs, plugin: &str) -> Vec<alloc::string::String> {
    let lines = logs.plugin_lines(plugin);
    lines.into_iter().map(|line| line.message).collect()
}

#[test]
fn a_plugin_that_logs_a_lot_pushes_out_no_lines_of_others_or_the_host() {
    let logs = Logs::new();
    let quiet = logs.written_by("ind.quiet");
    quiet.write_plugin_text(LogLevel::Info, "hello");
    let loud = logs.written_by("ind.loud");
    loud.write(LogLevel::Warn, "the host's line");
    for line in 0..MAX_LOG_LINES {
        loud.write_plugin_text(LogLevel::Info, &alloc::format!("{line}"));
    }
    loud.write(LogLevel::Error, "the host's last line");
    logs.write(LogLevel::Info, "about no plugin");

    let _taken = logs.take();
    assert_eq!(kept(&logs, "ind.quiet"), ["hello"]);
    let lines = kept(&logs, "ind.loud");
    assert_eq!(lines.len(), MAX_PLUGIN_LOG_LINES + 2);
    assert_eq!(lines[0], "the host's line", "in the order written");
    assert_eq!(lines[1], "500", "the newest are kept");
    assert_eq!(lines[MAX_PLUGIN_LOG_LINES], "999");
    assert_eq!(lines[MAX_PLUGIN_LOG_LINES + 1], "the host's last line");

    for line in 0..=MAX_HOST_LOG_LINES {
        loud.write(LogLevel::Info, &alloc::format!("host {line}"));
    }
    let lines = kept(&logs, "ind.loud");
    assert_eq!(lines.len(), MAX_PLUGIN_LOG_LINES + MAX_HOST_LOG_LINES);
    assert_eq!(lines[MAX_PLUGIN_LOG_LINES], "host 1", "its newest too");

    logs.forget_plugin("ind.loud");
    assert!(kept(&logs, "ind.loud").is_empty());
    assert_eq!(kept(&logs, "ind.quiet"), ["hello"]);
}

#[test]
fn a_plugins_lines_stay_within_its_bytes() {
    let logs = Logs::new();
    let written = logs.written_by("ind.sma");
    let half = "x".repeat(MAX_PLUGIN_LOG_BYTES / 2);
    written.write_plugin_text(LogLevel::Info, "first");
    written.write_plugin_text(LogLevel::Info, &half);
    written.write_plugin_text(LogLevel::Info, &half);
    assert_eq!(
        kept(&logs, "ind.sma"),
        [half.clone(), half.clone()],
        "two halves fit once the first line is gone"
    );
    written.write_plugin_text(LogLevel::Info, &"y".repeat(MAX_PLUGIN_LOG_BYTES + 1));
    assert_eq!(
        kept(&logs, "ind.sma").len(),
        2,
        "one too long pushes none out"
    );
    assert_eq!(logs.take().len(), 4, "the whole log has room for it");

    let half = "z".repeat(4 * 1024);
    written.write(LogLevel::Info, "first");
    written.write(LogLevel::Info, &half);
    written.write(LogLevel::Info, &half);
    assert_eq!(
        kept(&logs, "ind.sma")[2..],
        [half.clone(), half],
        "the host's lines have 8 KiB of their own"
    );
}

#[test]
fn a_line_says_what_its_instance_was_on_trial_for() {
    let logs = Logs::new();
    let written = logs.written_by("ind.sma").on_trial(Trial::NewBuild);
    let record = written.stop_record();
    written.write_plugin_text(LogLevel::Info, "from the new build");
    record.end_trial();
    written.write_plugin_text(LogLevel::Info, "from the plugin");
    logs.write(LogLevel::Info, "from nobody");
    let trials: Vec<_> = logs.take().into_iter().map(|line| line.trial).collect();
    assert_eq!(trials, [Some(Trial::NewBuild), None, None]);
}
