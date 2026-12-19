use achart_host_wasmtime::testing::{TestHost, plugin_node_in};
use achart_sdk::core::{
    ColumnSpec, ColumnType, ColumnValues, Graph, NodeDescription, Schema, Timestamp,
};
use achart_sdk::{Settings, SettingsCodec};

const FUEL: u64 = 10_000_000;

#[test]
fn it_outputs_one_count_column_keyed_by_time() {
    let host = TestHost::default();
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let (node, _link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();

    let expected = Schema {
        columns: vec![ColumnSpec::new("count", ColumnType::I64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    };
    assert_eq!(node.outputs(), [expected], "one count column keyed by time");
}

#[test]
fn each_update_adds_ten() {
    let host = TestHost::default();
    let wasm = achart_host_wasmtime::build_plugin!().unwrap();
    let settings = Settings::new().encode().unwrap();
    let (node, _link) = plugin_node_in(&host, &wasm, &settings, FUEL).unwrap();
    let mut graph = Graph::with_seed(1);
    let description = NodeDescription {
        kind: "test.counter".into(),
        settings,
        settings_version: 1,
    };
    let node = graph.add_node(node, description);

    let mut counts = Vec::new();
    for now in 0..3 {
        graph.wake(node);
        graph.step(Timestamp(now)).unwrap();
        let output = graph.output(node.output(0)).unwrap();
        let ColumnValues::I64(values) = &output.column("count").unwrap().values else {
            panic!("the count is an i64 column");
        };
        counts.push(values.clone());
    }

    assert_eq!(counts, [[10], [20], [30]], "one row each update, ten more");
}
