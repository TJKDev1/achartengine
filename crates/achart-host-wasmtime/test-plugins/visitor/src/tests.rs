use achart_host_wasmtime::testing::{
    Dependent, NeedProblem, NodeLink, TestHost, UnmetNeed, plugin_node_in, read_services,
};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{Graph, NodeDescription, NodeId, Timestamp};
use achart_sdk::host::LogLevel;

const FUEL: u64 = 10_000_000;

/// A node of the test plugin `package` in `graph`, run in `host`, and its link.
fn add(host: &TestHost, graph: &mut Graph, package: &str, kind: &str) -> (NodeId, NodeLink) {
    let wasm = achart_host_wasmtime::build_plugin!(package).unwrap();
    let settings = Settings::new().encode().unwrap();
    let (node, link) = plugin_node_in(host, &wasm, &settings, FUEL).unwrap();
    assert!(node.journaled(), "{kind} provides or needs a service");
    let description = NodeDescription {
        kind: kind.into(),
        settings,
        settings_version: 1,
    };
    (graph.add_node(node, description), link)
}

/// Runs a step at `now`, waking each node whose link has results first, and delivers the bus
/// after it, as an app does.
fn step(host: &TestHost, graph: &mut Graph, nodes: &[(NodeId, &NodeLink)], now: i64) {
    for &(node, link) in nodes {
        if link.has_results() {
            graph.wake(node);
        }
    }
    graph.step(Timestamp(now)).unwrap();
    let _unreached = host.bus.deliver();
}

fn infos(host: &TestHost) -> Vec<String> {
    host.logs
        .take()
        .into_iter()
        .filter(|line| line.level == LogLevel::Info)
        .map(|line| line.message)
        .collect()
}

#[test]
fn the_visitor_gets_its_greeting_from_the_greeter() {
    let host = TestHost::default();
    let mut graph = Graph::with_seed(1);
    let (greeter, greeter_link) = add(
        &host,
        &mut graph,
        "achart-test-plugin-greeter",
        "test.greeter",
    );
    let (visitor, visitor_link) = add(
        &host,
        &mut graph,
        "achart-test-plugin-visitor",
        "test.visitor",
    );
    assert_eq!(
        host.bus.unmet_needs(),
        [],
        "the greeter meets the visitor's need"
    );
    let nodes = [(greeter, &greeter_link), (visitor, &visitor_link)];

    step(&host, &mut graph, &nodes, 0);
    assert!(
        greeter_link.has_results(),
        "the request the visitor sent when it was built reached the greeter"
    );
    assert!(infos(&host).is_empty());
    step(&host, &mut graph, &nodes, 1);
    assert!(visitor_link.has_results(), "the answer reached the visitor");
    step(&host, &mut graph, &nodes, 2);
    assert_eq!(infos(&host), ["hello, visitor"]);
}

#[test]
fn the_bus_reports_the_visitors_need_until_a_greeter_is_installed() {
    let host = TestHost::default();
    let visitor_wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let refused = plugin_node_in(&host, &visitor_wasm, &settings, FUEL).unwrap_err();
    assert_eq!(
        refused.message, "`test.visitor` needs `greeting` ^1.1, which no installed plugin provides",
        "the call is refused, and so the node"
    );
    let need = read_services(&visitor_wasm).unwrap().needs.remove(0);
    assert_eq!(
        host.bus.unmet_needs(),
        [UnmetNeed {
            plugin: "test.visitor".into(),
            need: need.clone(),
            problem: NeedProblem::Missing,
        }],
        "installed all the same, as an app does at load"
    );

    let greeter_wasm = achart_host_wasmtime::build_plugin!("achart-test-plugin-greeter").unwrap();
    let greeter_services = read_services(&greeter_wasm).unwrap();
    assert_eq!(
        host.bus.install_services("test.greeter", greeter_services),
        [],
        "the greeter needs nothing"
    );
    assert_eq!(host.bus.unmet_needs(), []);
    assert_eq!(
        host.bus.dependents("test.greeter"),
        [Dependent {
            plugin: "test.visitor".into(),
            need,
            fallback: None,
        }],
        "removing the greeter would leave the visitor without one"
    );
}
