use achart_host_wasmtime::testing::{LogLine, TestHost, compare, plugin_node_in};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::Node;
use achart_sdk::host::LogLevel;
use achart_sources::RandomWalk;

use crate::logger;

fn line(level: LogLevel, message: &str) -> LogLine {
    LogLine {
        level,
        message: message.into(),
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
            line(LogLevel::Info, "walking from 100"),
            line(LogLevel::Debug, "update 1"),
            line(LogLevel::Debug, "update 2"),
        ],
        "the host refused the long line and kept the others, in order"
    );
}
