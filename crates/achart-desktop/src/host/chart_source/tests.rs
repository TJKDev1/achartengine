//! What the host says of a node's connection, whether or not a chart shows the node (#1146).

use achart_abi::{ConnectionState, Settings, SettingsCodec as _};
use achart_core::NodeId;

use crate::host::tests::{add, host, wake_and_step, wasm};
use crate::tests::empty_folder;
use crate::{Host, YourDefaults};

/// The test exchange as a node, which reports nothing when it's built, `Connected` in its first
/// update and `Reconnecting` in its second.
fn add_flaky_exchange(host: &mut Host) -> NodeId {
    let wasm = wasm("achart-test-plugin-exchange");
    let id = host.load_plugin(&wasm, &[]).unwrap();
    let settings = Settings::new().with("flaky", true).encode().unwrap();
    host.add_node(&id, settings, YourDefaults::none()).unwrap()
}

#[test]
fn a_nodes_connection_is_its_latest_report_without_a_chart() {
    let mut host = host(&empty_folder("connection-state"));
    let exchange = add_flaky_exchange(&mut host);
    assert_eq!(host.connection_state(exchange), None, "no report yet");
    wake_and_step(&mut host, exchange, 1);
    let connected = Some(ConnectionState::Connected);
    assert_eq!(host.connection_state(exchange), connected);
    wake_and_step(&mut host, exchange, 2);
    let reconnecting = Some(ConnectionState::Reconnecting);
    assert_eq!(host.connection_state(exchange), reconnecting);
    wake_and_step(&mut host, exchange, 3);
    assert_eq!(host.connection_state(exchange), reconnecting, "it stays");

    host.restart(exchange).unwrap();
    assert_eq!(host.connection_state(exchange), None, "a new instance");
    wake_and_step(&mut host, exchange, 4);
    assert_eq!(host.connection_state(exchange), connected);

    host.unload_plugin_keeping("test.exchange").unwrap();
    assert_eq!(host.connection_state(exchange), None, "it isn't running");
}

#[test]
fn a_node_that_never_reports_or_is_gone_has_no_connection() {
    let mut host = host(&empty_folder("connection-state-none"));
    let greeter = add(&mut host, "achart-test-plugin-greeter");
    wake_and_step(&mut host, greeter, 1);
    assert_eq!(host.connection_state(greeter), None, "it is no source");

    let exchange = add_flaky_exchange(&mut host);
    wake_and_step(&mut host, exchange, 2);
    assert!(host.connection_state(exchange).is_some());
    assert!(host.graph_mut().remove(exchange));
    assert_eq!(host.connection_state(exchange), None, "before the step too");
    let nowhere = host.connection_state(NodeId::from_index(99));
    assert_eq!(nowhere, None);
}
