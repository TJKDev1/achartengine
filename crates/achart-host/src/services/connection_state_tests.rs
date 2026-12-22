//! Reports of how a source's connection stands (ADR 0064).

use achart_abi::manifest::{Manifest, Role};
use achart_abi::{ConnectionState, ErrorKind, HostError, HostRequest, HostResponse};
use alloc::vec;

use super::{HostServices, Logs};
use crate::link::ShellMessage;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{Grants, Limits, NodeLink, Plugin, Region, Runtime, copy_in, copy_out};

/// An instance built from `services`, and its link.
fn instance(services: HostServices) -> (TestPlugin<HostServices>, NodeLink) {
    let link = services.link();
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    (
        TestRuntime.instantiate(&(), limits, services).unwrap(),
        link,
    )
}

fn services() -> HostServices {
    let manifest = Manifest {
        id: "test.exchange".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![],
        name: None,
        icon: None,
    };
    HostServices::new(Logs::new(), Grants::new(&manifest, &[]))
}

fn report(plugin: &mut TestPlugin<HostServices>, state: ConnectionState) -> HostResponse {
    let request = HostRequest::ConnectionState(state);
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

#[test]
fn a_nodes_latest_report_holds_through_a_failed_update() {
    let (mut node, link) = instance(services());
    assert_eq!(link.connection(), None, "no report yet");
    for state in [
        ConnectionState::Connecting,
        ConnectionState::Connected,
        ConnectionState::Reconnecting,
    ] {
        assert_eq!(report(&mut node, state), HostResponse::Done);
        assert_eq!(link.connection(), Some(state));
    }
    link.inbox().mark_failed();
    assert_eq!(
        link.connection(),
        Some(ConnectionState::Reconnecting),
        "a failed update leaves the connection as it was"
    );
    assert_eq!(
        report(&mut node, ConnectionState::Offline),
        HostResponse::Done
    );
    assert_eq!(link.connection(), Some(ConnectionState::Offline));
    let (_rebuilt, fresh) = instance(services());
    assert_eq!(fresh.connection(), None, "a rebuilt node starts with none");
}

#[test]
fn only_a_node_reports_its_connection() {
    let denied = |message: &str| {
        HostResponse::Error(HostError {
            kind: ErrorKind::Denied,
            message: message.into(),
        })
    };
    let (mut catalog, link) = instance(services().for_catalog());
    assert_eq!(
        report(&mut catalog, ConnectionState::Connected),
        denied("a catalog lists what a source loads, and shows no connection")
    );
    assert_eq!(link.connection(), None);
    let (mut palette, link) = instance(services().for_palette());
    assert_eq!(
        report(&mut palette, ConnectionState::Connected),
        denied("a palette instance serves the app and takes no other part in the bus")
    );
    assert_eq!(link.connection(), None);
    let (mut shell, link) = instance(services());
    link.set_shell_message(Some(ShellMessage::View));
    assert_eq!(
        report(&mut shell, ConnectionState::Connected),
        denied("the shell makes only log, measure, command state and its own calls")
    );
    assert_eq!(link.connection(), None);
}
