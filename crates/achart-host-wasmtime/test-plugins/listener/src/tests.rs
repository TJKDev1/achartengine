use achart_host_wasmtime::testing::{
    NodeLink, SentMessage, SocketMessage, TestHost, plugin_node_in,
};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, NodeId, Schema, Timestamp,
};
use achart_sdk::host::{ErrorKind, HostError};

const FUEL: u64 = 10_000_000;

/// A graph running the listener plugin in `host`.
struct Run {
    host: TestHost,
    graph: Graph,
    node: NodeId,
    link: NodeLink,
}

impl Run {
    fn new() -> Self {
        let host = TestHost::default();
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let settings = Settings::new().encode().unwrap();
        let (node, link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();
        assert!(node.journaled(), "a plugin with net is journaled");
        assert_eq!(
            node.outputs(),
            [Schema {
                columns: vec![
                    ColumnSpec::new("messages", ColumnType::I64),
                    ColumnSpec::new("last_bytes", ColumnType::I64),
                ],
                key: Some(ColumnType::Timestamp),
                tags: Vec::new(),
            }],
            "the ports the plugin declared"
        );
        let mut graph = Graph::with_seed(1);
        let description = NodeDescription {
            kind: "test.listener".into(),
            settings,
            settings_version: 1,
        };
        let node = graph.add_node(node, description);
        Self {
            host,
            graph,
            node,
            link,
        }
    }

    /// Reports events on the plugin's connection, as the app's backend would.
    fn report(&self, report: impl FnOnce(&mut achart_host_wasmtime::testing::SocketEvents)) {
        let mut net = self.host.net.borrow_mut();
        let events = net.sockets()[0]
            .events
            .as_mut()
            .expect("the stream is open");
        report(events);
    }

    /// Wakes the node, as an app does when its link has results, and runs a step at `now`.
    fn step(&mut self, now: i64) -> Result<(), String> {
        if self.link.has_results() {
            self.graph.wake(self.node);
        }
        self.graph
            .step(Timestamp(now))
            .map_err(|errors| format!("{errors:?}"))
    }

    /// The message count and last message's bytes the node output.
    fn output(&self) -> Option<(i64, i64)> {
        let output = self.graph.output(self.node.output(0))?;
        let column = |name| {
            let ColumnValues::I64(values) = &output.column(name)?.values else {
                panic!("{name} is an i64 column");
            };
            values.last().copied()
        };
        Some((column("messages")?, column("last_bytes")?))
    }
}

#[test]
fn messages_reach_the_plugin_across_updates() {
    let mut run = Run::new();
    {
        let mut net = run.host.net.borrow_mut();
        let [socket] = net.sockets() else {
            panic!("the plugin connected while it was built");
        };
        assert_eq!(socket.plugin, "test.listener");
        assert_eq!(
            socket.request.url.to_string(),
            "wss://stream.example.com/trades"
        );
        assert_eq!(socket.request.protocols, ["v1"]);
    }
    run.report(|events| events.opened("v1").unwrap());
    run.step(0).unwrap();
    assert_eq!(run.output(), None, "no message yet");
    assert_eq!(
        run.host.net.borrow_mut().sockets()[0].sent,
        [SentMessage::Text("subscribe".into())],
        "it subscribed once the connection opened"
    );
    run.report(|events| {
        events.message(SocketMessage::Text("101.5")).unwrap();
        events.message(SocketMessage::Text("101")).unwrap();
    });
    run.step(1).unwrap();
    assert_eq!(
        run.output(),
        Some((2, 3)),
        "both messages, the last of 3 bytes"
    );
    run.report(|events| events.message(SocketMessage::Text("99.25")).unwrap());
    run.step(2).unwrap();
    assert_eq!(run.output(), Some((3, 5)));
}

#[test]
fn the_end_of_the_connection_fails_the_update_that_brings_it() {
    let mut run = Run::new();
    run.report(|events| events.opened("").unwrap());
    run.step(0).unwrap();
    let events = run.host.net.borrow_mut().sockets()[0]
        .events
        .take()
        .unwrap();
    events.closed(1001, "going away");
    let error = run.step(1).unwrap_err();
    assert!(error.contains("closed with 1001: going away"), "{error}");

    let mut run = Run::new();
    let events = run.host.net.borrow_mut().sockets()[0]
        .events
        .take()
        .unwrap();
    events.fail(HostError {
        kind: ErrorKind::Failed,
        message: "TLS failed".into(),
    });
    let error = run.step(0).unwrap_err();
    assert!(error.contains("TLS failed"), "{error}");
}

#[test]
fn removing_the_node_closes_the_connection() {
    let mut run = Run::new();
    run.report(|events| events.opened("v1").unwrap());
    run.step(0).unwrap();
    assert!(run.graph.remove(run.node));
    assert!(
        run.host.net.borrow_mut().sockets()[0].closed,
        "the plugin's services were dropped with the node"
    );
}
