use achart_host_wasmtime::testing::{LogAuthor, LogLine, TestHost, compare, plugin_node_in};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{Graph, Node, NodeDescription, Timestamp};
use achart_sdk::host::LogLevel;
use achart_sources::RandomWalk;

use crate::logger;

fn line(level: LogLevel, message: &str, step: Option<Timestamp>) -> LogLine {
    LogLine {
        level,
        message: message.into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    }
}

#[test]
fn the_plugins_log_lines_reach_the_nodes_log() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05);
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let host = TestHost::default();
    let (plugin, _link) =
        plugin_node_in(&host, &wasm, &settings.encode().unwrap(), 10_000_000).unwrap();
    assert_eq!(
        plugin.outputs(),
        RandomWalk::new(100.0, 0.05).unwrap().outputs(),
        "the plugin has the walk's output"
    );
    // Natively the log calls do nothing, so the walk matches the wasm build's.
    let native = logger(&settings).unwrap();
    let outputs = compare(Box::new(native), plugin, &vec![Vec::new(); 2]).unwrap();
    assert_eq!(outputs.len(), 1, "the walk has one output");
    assert_eq!(
        host.logs.take(),
        [
            line(LogLevel::Info, "walking from 100", None),
            line(LogLevel::Debug, "update 1", Some(Timestamp(0))),
            line(LogLevel::Debug, "update 2", Some(Timestamp(1))),
        ],
        "the host refused the long line and kept the others with their step times, in order"
    );
}

#[test]
fn graph_steps_tag_log_lines_with_each_steps_time() {
    let settings = Settings::new()
        .with("start", 100.0)
        .with("volatility", 0.05)
        .encode()
        .unwrap();
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let host = TestHost::default();
    let (plugin, _link) = plugin_node_in(&host, &wasm, &settings, 10_000_000).unwrap();
    let mut graph = Graph::with_seed(7);
    let node = graph.add_node(
        plugin,
        NodeDescription {
            kind: "test.logger".into(),
            settings: settings.clone(),
            settings_version: 1,
        },
    );
    for now in [Timestamp(100), Timestamp(250)] {
        graph.wake(node);
        graph.step(now).unwrap();
    }
    // Starting another instance into the same host logs Init without a step.
    let (_reloaded, _link) = plugin_node_in(&host, &wasm, &settings, 10_000_000).unwrap();
    assert_eq!(
        host.logs.take(),
        [
            line(LogLevel::Info, "walking from 100", None),
            line(LogLevel::Debug, "update 1", Some(Timestamp(100))),
            line(LogLevel::Debug, "update 2", Some(Timestamp(250))),
            line(LogLevel::Info, "walking from 100", None),
        ],
        "Init has no step, and each graph step tags its log line"
    );
}
