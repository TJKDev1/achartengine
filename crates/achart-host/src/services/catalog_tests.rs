//! The app's calls to a source's catalog over the bus, and the services of a catalog
//! (ADR 0067).

use achart_abi::manifest::{Manifest, Role};
use achart_abi::services::{Provided, StaticNeeded, StaticServices};
use achart_abi::{
    CallResult, CallValue as _, ErrorKind, HostError, HostRequest, HostResponse, ServiceRequest,
    Services,
};
use achart_core::Licence;
use alloc::vec;
use alloc::vec::Vec;

use super::{HostServices, Logs};
use crate::bus::deliver_all;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, Delivered, Grants, Limits, NodeLink, Plugin as _, Provider, Region, Runtime, Version,
    copy_in, copy_out,
};

const EXCHANGE: &str = "test.exchange";
const FOLDER: &str = "test.folder";
const SEARCH: &str = "test.search";
const CATALOG: &str = "source.catalog";

/// What a source with a catalog provides: `source.catalog` at `version`.
fn source(version: &str) -> Services {
    Services {
        provides: vec![Provided {
            name: CATALOG.into(),
            version: Version::parse(version).unwrap(),
        }],
        needs: Vec::new(),
    }
}

/// What a plugin that searches every source needs: `source.catalog` `^0.1`.
fn search() -> Services {
    StaticServices {
        provides: &[],
        needs: &[StaticNeeded {
            name: CATALOG,
            range: "^0.1",
        }],
    }
    .to_services()
    .unwrap()
}

/// An instance of `plugin` on `bus`, a catalog's if `catalog`, and its link.
fn instance(
    bus: &Bus,
    plugin: &str,
    services: Services,
    catalog: bool,
) -> (TestPlugin<HostServices>, NodeLink) {
    let manifest = Manifest {
        id: plugin.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        name: None,
        icon: None,
    };
    let mut host = HostServices::new(Logs::new(), Grants::new(&manifest, &[]))
        .with_bus(bus.clone())
        .with_services(plugin, services);
    if catalog {
        host = host.for_catalog();
    }
    let link = host.link();
    link.read_licence().set(Some(Licence::default()));
    let limits = Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, host).unwrap();
    (plugin, link)
}

fn call(plugin: &mut TestPlugin<HostServices>, request: &HostRequest<'_>) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn serve(plugin: &mut TestPlugin<HostServices>) {
    assert_eq!(
        call(plugin, &HostRequest::Serve { service: CATALOG }),
        HostResponse::Pending { id: 0 }
    );
}

/// The result of serve call 0 that carries request `id`.
fn request(id: u64, bytes: &[u8]) -> CallResult {
    let value = ServiceRequest {
        id,
        request: bytes.to_vec(),
    };
    CallResult {
        id: 0,
        outcome: Ok(value.encode().unwrap()),
    }
}

fn failed(message: &str) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: message.into(),
    }
}

/// A bus with two sources and a plugin that needs their service.
fn bus() -> Bus {
    let bus = Bus::new();
    let _unmet = bus.install_services(FOLDER, source("0.2.3"));
    let _unmet = bus.install_services(EXCHANGE, source("0.1.0"));
    let _unmet = bus.install_services(SEARCH, search());
    bus
}

#[test]
fn providers_lists_every_plugin_that_provides_a_service_in_id_order() {
    let bus = bus();
    let version = |text| Version::parse(text).unwrap();
    assert_eq!(
        bus.providers(CATALOG),
        [
            Provider {
                plugin: EXCHANGE.into(),
                version: version("0.1.0"),
            },
            Provider {
                plugin: FOLDER.into(),
                version: version("0.2.3"),
            },
        ],
        "both sources, in whatever version, and not the plugin that needs it"
    );
    assert_eq!(bus.providers("greeting"), [], "no one provides it");
    bus.remove_services(EXCHANGE);
    assert_eq!(bus.providers(CATALOG).len(), 1, "a removed plugin is gone");
}

#[test]
fn the_app_pages_through_a_catalog_over_two_deliveries() {
    let bus = bus();
    let (mut catalog, link) = instance(&bus, EXCHANGE, source("0.1.0"), true);
    serve(&mut catalog);
    let reply = bus
        .call_catalog(EXCHANGE, CATALOG, b"page 1".to_vec())
        .unwrap();
    assert!(!link.has_results(), "the request waits for the delivery");
    deliver_all(&bus);
    assert_eq!(link.take_results(), [request(0, b"page 1")]);
    assert_eq!(reply.take(), None, "no answer yet");
    assert_eq!(
        call(
            &mut catalog,
            &HostRequest::Respond {
                request: 0,
                response: b"entries",
            }
        ),
        HostResponse::Done
    );
    assert_eq!(reply.take(), None, "the answer waits for the next delivery");
    deliver_all(&bus);
    assert_eq!(
        reply.take(),
        Some(Ok(Delivered {
            message: b"entries".to_vec(),
            licence: Licence::default(),
        }))
    );
    assert_eq!(reply.take(), None, "an answer is taken once");
}

#[test]
fn the_app_reaches_only_a_catalog_and_a_plugin_never_does() {
    let bus = bus();
    let (mut node, node_link) = instance(&bus, EXCHANGE, source("0.1.0"), false);
    serve(&mut node);
    let reply = bus.call_catalog(EXCHANGE, CATALOG, b"q".to_vec()).unwrap();
    let (mut catalog, catalog_link) = instance(&bus, EXCHANGE, source("0.1.0"), true);
    serve(&mut catalog);
    let (mut searcher, searcher_link) = instance(&bus, SEARCH, search(), false);
    assert_eq!(
        call(
            &mut searcher,
            &HostRequest::CallService {
                service: CATALOG,
                request: b"q",
            }
        ),
        HostResponse::Pending { id: 0 },
        "the need resolves to the exchange, the highest version ^0.1 takes"
    );
    deliver_all(&bus);
    assert_eq!(
        node_link.take_results(),
        [request(0, b"q")],
        "the plugin's call reaches the node, not the catalog"
    );
    assert_eq!(
        catalog_link.take_results(),
        [request(0, b"q")],
        "the app's call reaches the catalog, not the node"
    );
    assert_eq!(reply.take(), None);
    assert!(!searcher_link.has_results(), "the node hasn't answered");
}

#[test]
fn a_plugins_call_with_only_a_catalog_serving_fails() {
    let bus = bus();
    let (mut catalog, catalog_link) = instance(&bus, EXCHANGE, source("0.1.0"), true);
    serve(&mut catalog);
    let (mut searcher, searcher_link) = instance(&bus, SEARCH, search(), false);
    call(
        &mut searcher,
        &HostRequest::CallService {
            service: CATALOG,
            request: b"q",
        },
    );
    deliver_all(&bus);
    assert!(!catalog_link.has_results(), "no routing to catalogs (#322)");
    assert_eq!(
        searcher_link.take_results(),
        [CallResult {
            id: 0,
            outcome: Err(failed("no node of `test.exchange` serves `source.catalog`")),
        }]
    );
}

#[test]
fn a_call_to_a_plugin_with_no_catalog_fails_at_the_delivery() {
    let bus = bus();
    let (mut node, node_link) = instance(&bus, EXCHANGE, source("0.1.0"), false);
    serve(&mut node);
    let reply = bus.call_catalog(EXCHANGE, CATALOG, b"q".to_vec()).unwrap();
    deliver_all(&bus);
    assert!(
        !node_link.has_results(),
        "a node doesn't take the app's call"
    );
    assert_eq!(
        reply.take(),
        Some(Err(failed(
            "no catalog of `test.exchange` serves `source.catalog`"
        )))
    );
}

#[test]
fn a_dropped_reply_takes_its_request_and_its_answer_with_it() {
    let bus = bus();
    let (mut catalog, link) = instance(&bus, EXCHANGE, source("0.1.0"), true);
    serve(&mut catalog);
    drop(
        bus.call_catalog(EXCHANGE, CATALOG, b"gone".to_vec())
            .unwrap(),
    );
    let kept = bus
        .call_catalog(EXCHANGE, CATALOG, b"kept".to_vec())
        .unwrap();
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [request(0, b"kept")],
        "the dropped reply's request never reaches the catalog"
    );
    let late = bus
        .call_catalog(EXCHANGE, CATALOG, b"late".to_vec())
        .unwrap();
    deliver_all(&bus);
    assert_eq!(link.take_results(), [request(1, b"late")]);
    drop(late);
    let respond = |request| HostRequest::Respond {
        request,
        response: b"page",
    };
    assert_eq!(call(&mut catalog, &respond(1)), HostResponse::Done);
    assert_eq!(call(&mut catalog, &respond(0)), HostResponse::Done);
    deliver_all(&bus);
    assert!(kept.take().is_some_and(|answer| answer.is_ok()));
}

#[test]
fn failing_a_catalog_fails_its_requests_and_stops_its_serve_call() {
    let bus = bus();
    let (mut catalog, link) = instance(&bus, EXCHANGE, source("0.1.0"), true);
    serve(&mut catalog);
    let first = bus.call_catalog(EXCHANGE, CATALOG, b"1".to_vec()).unwrap();
    deliver_all(&bus);
    link.inbox().fail_all("the catalog failed: trapped");
    assert_eq!(
        first.take(),
        Some(Err(failed("the catalog failed: trapped"))),
        "at once, since nothing queues on the bus"
    );
    let second = bus.call_catalog(EXCHANGE, CATALOG, b"2".to_vec()).unwrap();
    deliver_all(&bus);
    assert_eq!(
        second.take(),
        Some(Err(failed(
            "no catalog of `test.exchange` serves `source.catalog`"
        ))),
        "its serve call ended"
    );
}

#[test]
fn a_catalogs_services_refuse_every_call_but_a_log_or_forget_while_the_host_probes() {
    let bus = bus();
    let (mut catalog, link) = instance(&bus, EXCHANGE, source("0.1.0"), true);
    assert!(link.is_catalog());
    link.set_probing(true);
    let probing = HostResponse::Error(HostError {
        kind: ErrorKind::Denied,
        message: "the host makes no calls while it checks that the plugin is a source".into(),
    });
    assert_eq!(
        call(&mut catalog, &HostRequest::Serve { service: CATALOG }),
        probing
    );
    assert_eq!(
        call(&mut catalog, &HostRequest::StorageGet { key: "symbols" }),
        probing
    );
    assert_eq!(
        call(
            &mut catalog,
            &HostRequest::Log {
                level: achart_abi::LogLevel::Info,
                message: "checking",
            }
        ),
        HostResponse::Done
    );
    assert!(
        matches!(
            call(&mut catalog, &HostRequest::Forget { id: 9 }),
            HostResponse::Error(HostError {
                kind: ErrorKind::Malformed,
                ..
            })
        ),
        "a forget is answered as ever"
    );
    link.set_probing(false);
    serve(&mut catalog);
}

#[test]
fn a_nodes_services_are_no_catalogs() {
    let bus = bus();
    let (_, link) = instance(&bus, EXCHANGE, source("0.1.0"), false);
    assert!(!link.is_catalog());
}

#[test]
fn a_catalog_takes_no_part_in_the_bus_but_serving_the_app() {
    let bus = bus();
    let (mut catalog, _link) = instance(&bus, EXCHANGE, search(), true);
    let refused = HostResponse::Error(HostError {
        kind: ErrorKind::Denied,
        message: "a catalog serves the app and takes no other part in the bus".into(),
    });
    let calls = [
        HostRequest::Publish {
            topic: "alert",
            message: b"x",
        },
        HostRequest::Subscribe { topic: "alert" },
        HostRequest::HandleCommands,
        HostRequest::CallService {
            service: CATALOG,
            request: b"q",
        },
    ];
    for request in &calls {
        assert_eq!(call(&mut catalog, request), refused, "{request:?}");
    }
    let (mut node, _link) = instance(&bus, SEARCH, search(), false);
    assert_eq!(
        call(
            &mut node,
            &HostRequest::CallService {
                service: CATALOG,
                request: b"q",
            }
        ),
        HostResponse::Pending { id: 0 },
        "a node of the same services may call"
    );
}
