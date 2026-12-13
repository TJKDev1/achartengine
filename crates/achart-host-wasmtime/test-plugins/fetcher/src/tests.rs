use achart_sdk::SettingsCodec;
use std::rc::Rc;

use achart_host_wasmtime::testing::{
    CannedSecrets, HttpResponse, NodeLink, Secret, SecretKind, TestHost, plugin_node_in,
};
use achart_sdk::Settings;
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, NodeId, Schema, Timestamp,
};
use achart_sdk::host::{ErrorKind, HostError, HttpMethod};

const FUEL: u64 = 10_000_000;

/// The URL the plugin's request reaches, with the HMAC-SHA256 of `symbol=BTC` under `Jefe`.
const URL: &str = concat!(
    "https://prices.example.com/last?symbol=BTC",
    "&signature=d5d7e68e9937e3aa2019d598af2025da9113f6f4d20929b5ef82e45169b2a351"
);

/// A host holding the user's secrets for the prices host: the token `prices-key` and the
/// signing key `prices-secret`.
fn host_with_secrets() -> TestHost {
    let mut secrets = CannedSecrets::new();
    let secret = |value: &str, kind| Secret {
        value: value.into(),
        kind,
        hosts: vec!["prices.example.com".into()],
    };
    secrets.set("prices-key", secret("tok-123", SecretKind::Token));
    secrets.set("prices-secret", secret("Jefe", SecretKind::SigningKey));
    TestHost {
        secrets: Rc::new(secrets),
        ..TestHost::default()
    }
}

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
                tags: Vec::new(),
            }],
            "the ports the plugin declared"
        );
        let mut graph = Graph::with_seed(1);
        let description = NodeDescription {
            kind: "test.fetcher".into(),
            settings,
            settings_version: 1,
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
    let host = host_with_secrets();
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
        [
            (String::from("accept"), String::from("text/plain")),
            (String::from("x-api-key"), String::from("tok-123")),
        ],
        "the plugin's header, then the token"
    );
}

#[test]
fn a_failed_request_fails_the_update_that_brings_it() {
    let host = host_with_secrets();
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

#[test]
fn a_secret_the_user_hasnt_set_fails_the_plugins_init() {
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let Err(error) = plugin_node_in(&TestHost::default(), &wasm, &settings, FUEL) else {
        panic!("the plugin starts without its secrets");
    };
    assert!(
        error
            .message
            .contains("the user hasn't set the secret \"prices-key\""),
        "{error:?}"
    );
}
