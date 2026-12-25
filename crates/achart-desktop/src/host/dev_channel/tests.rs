//! The channel's operations, answered by a host with real plugins, without a socket.

use std::path::Path;
use std::time::Duration;

use achart_core::{NodeId, Timestamp};
use achart_dev_channel::{ErrorAnswer, ErrorKind, Json, Request};
use achart_host::read_manifest;

use achart_abi::{Settings, SettingsCodec};

use super::super::tests::{host, wake_and_step, wasm};
use super::AppView;
use crate::YourDefaults;
use crate::dev_channel::{DevChannel, Options};
use crate::host::Host;
use crate::storage::FileStorage;
use crate::tests::empty_folder;
use crate::windows::WindowKey;

pub(super) fn opened(test: &str) -> (Host, DevChannel) {
    let folder = empty_folder(test);
    std::fs::create_dir_all(&folder).unwrap();
    let mut host = host(&folder.join("stores"));
    let channel = open_in(&mut host, &folder.join("dev"));
    (host, channel)
}

fn open_in(host: &mut Host, folder: &Path) -> DevChannel {
    host.open_dev_channel_with(&Options {
        folder,
        socket_folder: None,
        app: "Test 1.0",
        hello_within: Duration::from_secs(5),
    })
    .unwrap()
}

fn ask(host: &mut Host, op: &str, args: Option<Json>) -> Result<Json, ErrorAnswer> {
    ask_with(host, op, args, &AppView::default())
}

pub(super) fn ask_with(
    host: &mut Host,
    op: &str,
    args: Option<Json>,
    app: &AppView<'_>,
) -> Result<Json, ErrorAnswer> {
    let request = Request {
        id: 1,
        op: op.to_owned(),
        args,
    };
    host.answer_dev_request(&request, "test-tool 1.0", app)()
}

/// `text`, a JSON value, as request arguments.
pub(super) fn args(text: &str) -> Json {
    achart_dev_channel::Answer::from_line(&format!("{{\"id\":0,\"ok\":{text}}}"))
        .unwrap()
        .result
        .unwrap()
}

/// The member `name` of an object.
pub(super) fn get<'a>(json: &'a Json, name: &str) -> &'a Json {
    let Json::Object(members) = json else {
        panic!("{json:?} isn't an object");
    };
    members
        .iter()
        .find(|(member, _)| member == name)
        .map_or_else(|| panic!("no {name} in {json:?}"), |(_, value)| value)
}

fn items(json: &Json) -> &[Json] {
    let Json::Array(items) = json else {
        panic!("{json:?} isn't a list");
    };
    items
}

pub(super) fn text(json: &Json) -> &str {
    let Json::Str(text) = json else {
        panic!("{json:?} isn't text");
    };
    text
}

fn number(json: &Json) -> i128 {
    let Json::Number(text) = json else {
        panic!("{json:?} isn't a number");
    };
    text.parse().unwrap()
}

fn index(node: NodeId) -> i128 {
    i128::try_from(node.index()).unwrap()
}

/// A host with a logging node that has stepped at 10 and 20.
fn stepped_logger(test: &str) -> (Host, DevChannel, NodeId) {
    let (mut host, channel, node) = logger(test);
    wake_and_step(&mut host, node, 10);
    wake_and_step(&mut host, node, 20);
    (host, channel, node)
}

/// A host with a logging node that hasn't stepped yet.
fn logger(test: &str) -> (Host, DevChannel, NodeId) {
    let (mut host, channel) = opened(test);
    let wasm = wasm("achart-test-plugin-logger");
    let id = host.load_plugin(&wasm, &[]).unwrap();
    let node = add_logger(&mut host, &id);
    (host, channel, node)
}

fn add_logger(host: &mut Host, id: &str) -> NodeId {
    let settings = Settings::new()
        .with("url", "private")
        .with("start", 100.0)
        .with("volatility", 0.1)
        .encode()
        .unwrap();
    host.add_node(id, settings, YourDefaults::none()).unwrap()
}

#[test]
fn graph_nodes_lists_each_node_with_its_settings_and_step() {
    let (mut host, _channel, node) = stepped_logger("dev-graph-nodes");
    let answer = ask(&mut host, "graph.nodes", None).unwrap();
    assert_eq!(number(get(&answer, "step")), 20, "the latest step");
    let nodes = items(get(&answer, "nodes"));
    assert_eq!(nodes.len(), 1, "one node");
    let first = &nodes[0];
    assert_eq!(number(get(first, "id")), index(node), "its id");
    assert_eq!(text(get(first, "plugin")), "test.logger", "its plugin");
    assert!(
        matches!(get(get(first, "settings"), "start"), Json::Number(_)),
        "a number setting shows as it is: {first:?}"
    );
    assert_eq!(get(get(first, "settings"), "url"), &args(r#"{"length":7}"#));
    assert_eq!(get(first, "owner"), &Json::Null, "no owner");
    assert_eq!(
        items(get(first, "inputs")).len(),
        0,
        "a source has no wires in"
    );
}

#[test]
fn a_sensitive_plugins_logs_are_refused_and_it_is_listed_as_sensitive() {
    let (mut host, _channel) = opened("dev-sensitive");
    let wasm = wasm("achart-test-plugin-fetcher");
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap();

    let refused = ask(
        &mut host,
        "logs.read",
        Some(args(r#"{"plugin":"test.fetcher"}"#)),
    )
    .unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Refused, "{refused}");

    let plugins = ask(&mut host, "plugins.list", None).unwrap();
    let listed = &items(get(&plugins, "plugins"))[0];
    assert_eq!(get(listed, "sensitive"), &Json::Bool(true), "{listed:?}");
}

#[test]
fn graph_hash_gives_each_nodes_output_hash() {
    let (mut host, _channel, node) = stepped_logger("dev-graph-hash");
    let all = ask(&mut host, "graph.hash", None).unwrap();
    let named = ask(
        &mut host,
        "graph.hash",
        Some(args(&format!(r#"{{"nodes":[{}]}}"#, node.index()))),
    )
    .unwrap();
    assert_eq!(all, named, "every node is the one node");
    let hash = text(get(&items(get(&all, "nodes"))[0], "hash"));
    let output = host.graph().output(node.output(0));
    assert_eq!(
        hash,
        format!("{:016x}", achart_host::outputs_hash(&[output])),
        "the DESIGN §7 hash of its outputs"
    );
    let missing = ask(&mut host, "graph.hash", Some(args(r#"{"nodes":[99]}"#))).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::NotFound, "{missing}");
    let bad = ask(&mut host, "graph.hash", Some(args(r#"{"nodes":"all"}"#))).unwrap_err();
    assert_eq!(bad.kind, ErrorKind::BadRequest, "{bad}");
}

#[test]
fn logs_read_pages_through_the_lines_with_their_source() {
    let (mut host, _channel, node) = stepped_logger("dev-logs");
    let _taken = host.logs().take();
    let about_it = host.logs().written_by("test.logger");
    about_it.write(achart_host::LogLevel::Warn, "from the host");
    let first = ask(&mut host, "logs.read", Some(args(r#"{"limit":1}"#))).unwrap();
    let lines = items(get(&first, "lines"));
    assert_eq!(lines.len(), 1, "the limit");
    assert_eq!(text(get(&lines[0], "plugin")), "test.logger", "its plugin");
    assert_eq!(text(get(&lines[0], "author")), "plugin");
    assert_eq!(text(get(&lines[0], "trial")), "start", "from Init");
    assert!(number(get(&lines[0], "written_at")) > 0, "the wall clock");
    assert_eq!(
        get(&lines[0], "node"),
        &Json::Null,
        "Init's lines come before the node has its id"
    );
    let next = number(get(&first, "next"));
    assert_eq!(
        next,
        number(get(&lines[0], "n")),
        "next is the last line read"
    );

    let rest = ask(
        &mut host,
        "logs.read",
        Some(args(&format!(r#"{{"after":{next}}}"#))),
    )
    .unwrap();
    let rest_lines = items(get(&rest, "lines"));
    assert!(
        !rest_lines.is_empty(),
        "the app's take left them for the channel"
    );
    assert!(
        rest_lines.iter().all(|line| number(get(line, "n")) > next),
        "only lines after the cursor"
    );
    let from_host = rest_lines
        .iter()
        .find(|line| text(get(line, "message")) == "from the host")
        .expect("the host's line");
    assert_eq!(text(get(from_host, "author")), "host");
    assert_eq!(get(from_host, "trial"), &Json::Null);
    let stepped = rest_lines
        .iter()
        .find(|line| get(line, "step") == &Json::Number("20".to_owned()))
        .expect("a line names the step that wrote it");
    assert_eq!(number(get(stepped, "node")), index(node), "and its node");
    let unknown = ask(&mut host, "logs.read", Some(args(r#"{"plugin":"nope"}"#))).unwrap_err();
    assert_eq!(unknown.kind, ErrorKind::NotFound, "{unknown}");
    let other_node = ask(&mut host, "logs.read", Some(args(r#"{"node":99}"#))).unwrap();
    assert!(
        items(get(&other_node, "lines")).is_empty(),
        "another node's"
    );
}

#[test]
fn usage_read_gives_each_update_and_each_nodes_newest() {
    let (mut host, _channel, node) = stepped_logger("dev-usage");
    let read = ask(
        &mut host,
        "usage.read",
        Some(args(&format!(r#"{{"node":{}}}"#, node.index()))),
    )
    .unwrap();
    let usage = items(get(&read, "usage"));
    assert_eq!(usage.len(), 2, "two updates: {read:?}");
    assert_eq!(
        number(get(&usage[1], "step")),
        20,
        "the second update's step"
    );
    assert!(
        matches!(get(&usage[1], "fuel"), Json::Number(_)),
        "its fuel"
    );
    assert_eq!(number(get(&read, "next")), 2, "next is the last entry");

    let newest = ask(&mut host, "usage.read", None).unwrap();
    let nodes = items(get(&newest, "nodes"));
    assert_eq!(nodes.len(), 1, "one metered node");
    assert_eq!(number(get(get(&nodes[0], "newest"), "n")), 2, "its newest");
    let missing = ask(&mut host, "usage.read", Some(args(r#"{"node":99}"#))).unwrap_err();
    assert_eq!(missing.kind, ErrorKind::NotFound, "{missing}");
}

#[test]
fn plugins_list_and_commands_list_show_what_is_loaded() {
    let (mut host, _channel) = opened("dev-plugins");
    let wasm = wasm("achart-test-plugin-marker");
    let manifest = read_manifest(&wasm).unwrap();
    host.load_plugin(&wasm, &manifest.permissions).unwrap();
    let plugins = ask(&mut host, "plugins.list", None).unwrap();
    let marker = &items(get(&plugins, "plugins"))[0];
    assert_eq!(text(get(marker, "id")), manifest.id, "its id");
    assert_eq!(get(marker, "linked"), &Json::Bool(false), "not linked");
    assert_eq!(
        get(marker, "sensitive"),
        &Json::Bool(false),
        "not sensitive"
    );

    let commands = ask(&mut host, "commands.list", None).unwrap();
    let ids: Vec<&str> = items(get(&commands, "commands"))
        .iter()
        .map(|command| text(get(command, "id")))
        .collect();
    assert_eq!(
        ids,
        ["mark", "clear", "show-marks"],
        "its commands but mark-at, which declares itself sensitive"
    );
}

#[test]
fn app_info_lists_the_windows_and_versions() {
    let (mut host, _channel) = opened("dev-app-info");
    let app = AppView {
        windows: vec![(WindowKey(4), "Main".to_owned())],
        ..AppView::default()
    };
    let info = ask_with(&mut host, "app.info", None, &app).unwrap();
    assert_eq!(text(get(&info, "app")), "Test 1.0", "the app");
    assert_eq!(get(&info, "step"), &Json::Null, "no step yet");
    let window = &items(get(&info, "windows"))[0];
    assert_eq!(number(get(window, "key")), 4, "its key");
    assert_eq!(text(get(window, "title")), "Main", "its title");
}

#[test]
fn render_requires_arguments_and_unknown_operations_are_rejected() {
    let (mut host, _channel) = opened("dev-later");
    let error = ask(&mut host, "render.chart", None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadRequest);
    let unknown = ask(&mut host, "graph.edit", None).unwrap_err();
    assert_eq!(unknown.kind, ErrorKind::UnknownOp, "{unknown}");
    let bad = ask(&mut host, "graph.nodes", Some(args("[1]"))).unwrap_err();
    assert_eq!(
        bad.kind,
        ErrorKind::BadRequest,
        "arguments that aren't an object"
    );
}

#[test]
fn closing_frees_the_histories_and_reopening_starts_afresh() {
    let (mut host, channel, node) = stepped_logger("dev-reopen");
    drop(channel);
    host.serve_dev_channel(&AppView::default());
    assert!(
        host.logs().history_after(0).is_none(),
        "the log history is freed"
    );
    wake_and_step(&mut host, node, 30);

    let folder = empty_folder("dev-reopen-again");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.join("dev");
    let _channel = open_in(&mut host, &folder);
    let read = ask(&mut host, "usage.read", None).unwrap();
    assert!(
        items(get(&read, "nodes")).is_empty(),
        "no usage from before"
    );
    assert_eq!(get(&read, "step"), &Json::Null, "no step since it opened");
}

#[test]
fn a_node_the_graph_builds_names_itself_from_init_on() {
    let (mut host, _channel, node) = stepped_logger("dev-restart");
    host.restart(node).unwrap();
    let read = ask(
        &mut host,
        "logs.read",
        Some(args(&format!(r#"{{"node":{}}}"#, node.index()))),
    )
    .unwrap();
    assert!(
        items(get(&read, "lines"))
            .iter()
            .any(
                |line| text(get(line, "message")).starts_with("walking from")
                    && get(line, "step") == &Json::Null
            ),
        "the restart's Init line names the node: {read:?}"
    );
}

#[test]
fn a_restarted_node_whose_new_meter_reaches_the_old_count_keeps_each_update() {
    let (mut host, _channel, node) = logger("dev-rusage");
    wake_and_step(&mut host, node, 10);
    host.restart(node).unwrap();
    // The new meter has counted one update, as the old one had when the history last read it.
    wake_and_step(&mut host, node, 20);
    let read = ask(
        &mut host,
        "usage.read",
        Some(args(&format!(r#"{{"node":{}}}"#, node.index()))),
    )
    .unwrap();
    let steps: Vec<i128> = items(get(&read, "usage"))
        .iter()
        .map(|entry| number(get(entry, "step")))
        .collect();
    assert_eq!(
        steps,
        [10, 20],
        "both updates, before and after the restart"
    );
}

/// Closes `channel`, lets the loop see it closed, and opens another in a folder for `test`.
fn reopen(host: &mut Host, channel: DevChannel, test: &str) -> DevChannel {
    drop(channel);
    host.serve_dev_channel(&AppView::default());
    let folder = empty_folder(test);
    std::fs::create_dir_all(&folder).unwrap();
    open_in(host, &folder.join("dev"))
}

#[test]
fn a_cursor_from_an_earlier_opening_starts_again_with_reset() {
    let (mut host, channel, node) = stepped_logger("dev-stale");
    let first = ask(&mut host, "logs.read", None).unwrap();
    let session = text(get(&first, "session")).to_owned();
    let next = number(get(&first, "next"));
    assert!(next > 1, "a few lines read: {first:?}");
    assert_eq!(get(&first, "reset"), &Json::Bool(false), "a fresh read");

    let _channel = reopen(&mut host, channel, "dev-stale2");
    // More lines than before the reopen, so the old cursor is within the new numbers and only
    // its session tells it apart.
    for now in 30..30 + i64::try_from(next).unwrap() {
        wake_and_step(&mut host, node, now);
    }

    let stale = format!(r#"{{"after":{next},"session":"{session}"}}"#);
    let read = ask(&mut host, "logs.read", Some(args(&stale))).unwrap();
    assert_ne!(text(get(&read, "session")), session, "a new session");
    assert_eq!(
        get(&read, "reset"),
        &Json::Bool(true),
        "another session's cursor"
    );
    assert_eq!(
        number(get(&items(get(&read, "lines"))[0], "n")),
        1,
        "the page starts at the oldest line"
    );

    let current = text(get(&read, "session")).to_owned();
    let newest = ask(&mut host, "logs.read", Some(args(r#"{"limit":1000}"#))).unwrap();
    let newest = number(get(&newest, "next"));
    let caught_up = ask(
        &mut host,
        "logs.read",
        Some(args(&format!(
            r#"{{"after":{newest},"session":"{current}"}}"#
        ))),
    )
    .unwrap();
    assert_eq!(
        get(&caught_up, "reset"),
        &Json::Bool(false),
        "a cursor at the newest line"
    );
    assert!(items(get(&caught_up, "lines")).is_empty(), "nothing new");
    let past = ask(&mut host, "logs.read", Some(args(r#"{"after":1000000}"#))).unwrap();
    assert_eq!(
        get(&past, "reset"),
        &Json::Bool(true),
        "a cursor past the newest line"
    );
    assert_usage_resets(&mut host, node, &session, next);
}

/// Checks that `usage.read` with an earlier `session`'s cursor starts again from the oldest
/// entry: the `updates` since the channel opened.
fn assert_usage_resets(host: &mut Host, node: NodeId, session: &str, updates: i128) {
    let usage = ask(
        host,
        "usage.read",
        Some(args(&format!(
            r#"{{"node":{},"session":"{session}","after":2}}"#,
            node.index()
        ))),
    )
    .unwrap();
    assert_eq!(get(&usage, "reset"), &Json::Bool(true), "usage too");
    assert_eq!(
        items(get(&usage, "usage")).len(),
        usize::try_from(updates).unwrap(),
        "the updates since it opened"
    );
}

#[test]
fn commands_list_leaves_out_a_shells_commands() {
    let (mut host, _channel) = opened("dev-shell-cmds");
    let wasm = wasm("achart-test-plugin-shell");
    host.load_plugin(&wasm, &[]).unwrap();
    let commands = ask(&mut host, "commands.list", None).unwrap();
    assert!(
        items(get(&commands, "commands")).is_empty(),
        "the shell's commands are the user's: {commands:?}"
    );
}

#[test]
fn logs_read_by_plugin_keeps_that_plugins_lines_and_refuses_a_large_limit() {
    let (mut host, _channel, _node) = stepped_logger("dev-logs-plugin");
    let read = ask(
        &mut host,
        "logs.read",
        Some(args(r#"{"plugin":"test.logger"}"#)),
    )
    .unwrap();
    let lines = items(get(&read, "lines"));
    assert!(!lines.is_empty(), "the logger's lines");
    assert!(
        lines
            .iter()
            .all(|line| text(get(line, "plugin")) == "test.logger"),
        "only the logger's"
    );
    let levels: Vec<&str> = lines.iter().map(|line| text(get(line, "level"))).collect();
    assert!(
        levels.contains(&"debug") && levels.contains(&"info"),
        "levels by name: {levels:?}"
    );
    let too_many = ask(&mut host, "logs.read", Some(args(r#"{"limit":1001}"#))).unwrap_err();
    assert_eq!(too_many.kind, ErrorKind::BadRequest, "{too_many}");
}

#[test]
fn logs_read_names_the_price_feed_that_wrote_a_line() {
    let (mut host, _channel) = opened("dev-logs-feed");
    let store = empty_folder("dev-logs-feed-stores");
    host.open_feeds(FileStorage::new(store, 1_000));
    let wasm = wasm("achart-test-plugin-feed");
    let id = host.load_plugin(&wasm, &[]).unwrap();
    let schema = achart_host::read_settings_schema(&wasm).unwrap().unwrap();
    let settings = schema.defaults().with("fails", "init").encode().unwrap();
    let _first = host.start_feed(&id, settings.clone(), 1).unwrap();
    host.step(Timestamp(1)).unwrap();
    let feed = host.start_feed(&id, settings, 1).unwrap();
    host.step(Timestamp(2)).unwrap();
    let read = ask(&mut host, "logs.read", None).unwrap();
    let line = items(get(&read, "lines")).last().unwrap();
    assert_eq!(u64::try_from(number(get(line, "feed"))), Ok(feed.0));
    assert_eq!(get(line, "node"), &Json::Null);
}

#[test]
fn graph_nodes_lists_the_wires_into_each_node_and_shows_its_columns() {
    let (mut host, _channel) = opened("dev-wires");
    let walk = super::super::tests::add(&mut host, "achart-test-plugin-random-walk");
    let wasm = wasm("achart-plugin-sma");
    let sma_id = host.load_plugin(&wasm, &[]).unwrap();
    let schema = achart_host::read_settings_schema(&wasm).unwrap().unwrap();
    let sma = host
        .add_node(
            &sma_id,
            schema.defaults().encode().unwrap(),
            YourDefaults::none(),
        )
        .unwrap();
    host.graph_mut()
        .connect(walk.output(0), sma.input(0))
        .unwrap();

    let answer = ask(&mut host, "graph.nodes", None).unwrap();
    let nodes = items(get(&answer, "nodes"));
    let node_of = |id: NodeId| {
        nodes
            .iter()
            .find(|item| number(get(item, "id")) == index(id))
            .unwrap()
    };
    assert!(
        items(get(node_of(walk), "inputs")).is_empty(),
        "the walk's wire goes out, not in"
    );
    let wires = items(get(node_of(sma), "inputs"));
    assert_eq!(wires.len(), 1, "one wire into the SMA");
    assert_eq!(number(get(&wires[0], "from")), index(walk), "from the walk");
    assert_eq!(text(get(&wires[0], "edge")), "forward", "a forward wire");
    let Json::Object(settings) = get(node_of(sma), "settings") else {
        panic!("the SMA's settings");
    };
    assert!(
        settings
            .iter()
            .any(|(_, value)| matches!(value, Json::Str(_))),
        "a column setting shows as it is: {settings:?}"
    );
}

mod plugins;

mod recordings;
mod whose;
