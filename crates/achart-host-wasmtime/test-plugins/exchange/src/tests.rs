use achart_host_wasmtime::testing::{TestHost, plugin_node_in};
use achart_sdk::Settings;
use achart_sdk::SettingsCodec;
use achart_sdk::core::{ColumnValues, Graph, NodeDescription, Timestamp};
use achart_sdk::host::source::ConnectionState;

const FUEL: u64 = 10_000_000;

#[test]
fn it_reports_connecting_then_connected_and_makes_a_bar_each_update() {
    let host = TestHost::default();
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let (node, link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();
    assert_eq!(link.connection(), Some(ConnectionState::Connecting));
    let mut graph = Graph::with_seed(1);
    let description = NodeDescription {
        kind: "test.exchange".into(),
        settings,
        settings_version: 1,
    };
    let node = graph.add_node(node, description);
    for now in [1, 2] {
        assert!(graph.wake(node));
        graph.step(Timestamp(now)).unwrap();
    }
    assert_eq!(link.connection(), Some(ConnectionState::Connected));
    let bars = graph.output(node.output(0)).unwrap();
    assert_eq!(
        bars.column("close").map(|column| &column.values),
        Some(&ColumnValues::F64(vec![100.0, 101.0]))
    );
}

#[test]
fn a_flaky_one_says_nothing_when_built_and_reconnects_in_its_second_update() {
    let host = TestHost::default();
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().with("flaky", true).encode().unwrap();
    let (node, link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();
    assert_eq!(link.connection(), None);
    let mut graph = Graph::with_seed(1);
    let description = NodeDescription {
        kind: "test.exchange".into(),
        settings,
        settings_version: 1,
    };
    let node = graph.add_node(node, description);
    let reports = [1, 2, 3].map(|now| {
        assert!(graph.wake(node));
        graph.step(Timestamp(now)).unwrap();
        link.connection().unwrap()
    });
    let (connected, reconnecting) = (ConnectionState::Connected, ConnectionState::Reconnecting);
    assert_eq!(reports, [connected, reconnecting, reconnecting]);
}

#[test]
fn it_has_no_inputs_and_outputs_closes_keyed_by_time() {
    use achart_sdk::core::{ColumnSpec, ColumnType, Schema};

    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let (node, _link) = plugin_node_in(&TestHost::default(), &wasm, &settings, FUEL).unwrap();
    assert!(node.inputs().is_empty(), "no inputs");
    assert_eq!(
        node.outputs(),
        [Schema {
            columns: vec![ColumnSpec::new("close", ColumnType::F64)],
            key: Some(ColumnType::Timestamp),
            tags: Vec::new(),
        }]
    );
}
