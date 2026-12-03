use achart_host_wasmtime::testing::{HttpResponse, NodeLink, TestHost, plugin_node_in};
use achart_sdk::Settings;
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, NodeId, Schema, Timestamp,
};
use achart_sdk::host::{ErrorKind, HostError, HttpMethod};

const FUEL: u64 = 10_000_000;

const URL: &str = "https://prices.example.com/last";

/// A graph running the fetcher plugin in `host`.
struct Run {
    graph: Graph,
    node: NodeId,
    link: NodeLink,
}

impl Run {
    fn new(host: &TestHost) -> Self {
        let wasm = achart_host_wasmtime::build_plugin!().unwrap();
        let settings = Settings::new().encode().unwrap();
        let (node, link) = plugin_node_in(host, &wasm, &settings, FUEL).unwrap();
        assert!(node.journaled(), "a plugin with net is journaled");
        assert_eq!(
            node.outputs(),
            [Schema {
                columns: vec![
                    ColumnSpec::new("status", ColumnType::I64),
                    ColumnSpec::new("bytes", ColumnType::I64),
                ],
                key: Some(ColumnType::Timestamp),
            }],
            "the ports the plugin declared"
        );
        let mut graph = Graph::with_seed(1);
        let description = NodeDescription {
            kind: "test.fetcher".into(),
            settings,
        };
        let node = graph.add_node(node, description);
        Self { graph, node, link }
    }

    /// The status and body length the node output.
    fn output(&self) -> Option<(i64, i64)> {
        let output = self.graph.output(self.node.output(0))?;
        let column = |name| {
            let ColumnValues::I64(values) = &output.column(name)?.values else {
                panic!("{name} is an i64 column");
            };
            values.last().copied()
        };
        Some((column("status")?, column("bytes")?))
    }
}

#[test]
fn the_response_reaches_the_plugin() {
    let host = TestHost::default();
    let response = HttpResponse {
        status: 200,
        headers: vec![("content-type".into(), "text/plain".into())],
        body: b"101.5".to_vec(),
    };
    host.net.borrow_mut().respond(URL, Ok(response));
    let mut run = Run::new(&host);
    // The canned network answers the request during Init, so its result waits for the first
    // update.
    assert!(run.link.has_results(), "the response waits for the node");
    run.graph.step(Timestamp(0)).unwrap();
    assert_eq!(run.output(), Some((200, 5)), "the status and body length");
    assert!(!run.link.has_results(), "the update took the response");
    let net = host.net.borrow();
    let [(plugin, request)] = net.sent() else {
        panic!("one request was sent, not {:?}", net.sent());
    };
    assert_eq!(plugin, "test.fetcher");
    assert_eq!(request.method, HttpMethod::Get);
    assert_eq!(request.url.to_string(), URL);
    assert_eq!(
        request.headers,
        [(String::from("accept"), String::from("text/plain"))]
    );
}

#[test]
fn a_failed_request_fails_the_update_that_brings_it() {
    let host = TestHost::default();
    host.net.borrow_mut().respond(
        URL,
        Err(HostError {
            kind: ErrorKind::Failed,
            message: "the connection timed out".into(),
        }),
    );
    let mut run = Run::new(&host);
    let errors = run.graph.step(Timestamp(0)).unwrap_err();
    let shown = format!("{errors:?}");
    assert!(shown.contains("the connection timed out"), "{shown}");
}
