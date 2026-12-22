//! The app's calls to a palette provider over the bus, its refusals and licence tracking
//! (ADR 0075).

use achart_abi::commands::{Command, Commands};
use achart_abi::manifest::{Manifest, Orders, Permission, Role};
use achart_abi::palette::{ASK_SERVICE, ASK_VERSION, SEARCH_SERVICE, SEARCH_VERSION};
use achart_abi::services::{Needed, Provided, VersionRange};
use achart_abi::shell::ShellCall;
use achart_abi::{
    CallResult, CallValue as _, ErrorKind, HostError, HostRequest, HostResponse, HttpMethod,
    HttpResponse, ServiceRequest, Services,
};
use achart_core::{Licence, LicenceRule};
use achart_draw::text::Run;
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Font, Weight};
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{HostServices, Logs};
use crate::bus::deliver_all;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, CannedNet, Delivered, Grants, Limits, NetBackend, NodeLink, Plugin as _, Provider, Region,
    Runtime, Version, copy_in, copy_out,
};

const PROVIDER: &str = "test.assistant";
const OTHER: &str = "test.headlines";
const CALLER: &str = "test.caller";
const CATALOG_SERVICE: &str = "source.catalog";

#[derive(Clone, Copy)]
enum Instance {
    Node,
    Catalog,
    Palette,
}

fn provider_services() -> Services {
    Services {
        provides: vec![
            Provided {
                name: SEARCH_SERVICE.into(),
                version: Version::parse(SEARCH_VERSION).unwrap(),
            },
            Provided {
                name: ASK_SERVICE.into(),
                version: Version::parse(ASK_VERSION).unwrap(),
            },
            Provided {
                name: CATALOG_SERVICE.into(),
                version: Version::parse("0.1.0").unwrap(),
            },
        ],
        needs: vec![Needed {
            name: "greeting".into(),
            range: VersionRange::parse("^1.0").unwrap(),
        }],
    }
}

fn caller_services(service: &str) -> Services {
    // Ask is at 0.2 since the plugin command step (#512); search and catalogs are at 0.1.
    let range = if service == ASK_SERVICE {
        "^0.2"
    } else {
        "^0.1"
    };
    Services {
        provides: Vec::new(),
        needs: vec![Needed {
            name: service.into(),
            range: VersionRange::parse(range).unwrap(),
        }],
    }
}

fn all_permissions() -> Vec<Permission> {
    vec![
        Permission::Net(vec!["api.example.com".into()]),
        Permission::Storage,
        Permission::Secrets(vec!["api_key".into()]),
        Permission::Orders(Orders::Live),
        Permission::Notify,
        Permission::Bus {
            publish: vec!["alert".into()],
            subscribe: vec!["alert".into()],
        },
        Permission::Clipboard,
        Permission::FilesPick,
        Permission::ReadGraph,
    ]
}

fn instance(
    bus: &Bus,
    plugin: &str,
    services: Services,
    kind: Instance,
) -> (TestPlugin<HostServices>, NodeLink) {
    let net = Rc::new(RefCell::new(CannedNet::new()));
    instance_with_net(bus, plugin, services, kind, &net)
}

fn instance_with_net(
    bus: &Bus,
    plugin: &str,
    services: Services,
    kind: Instance,
    net: &Rc<RefCell<CannedNet>>,
) -> (TestPlugin<HostServices>, NodeLink) {
    let permissions = all_permissions();
    let manifest = Manifest {
        id: plugin.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.clone(),
        name: None,
        icon: None,
    };
    let commands = Commands {
        commands: vec![Command::new("run", "Run")],
        keybindings: Vec::new(),
        menu: Vec::new(),
    };
    let net_backend: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<CannedNet>>::clone(net);
    let mut host = HostServices::new(Logs::new(), Grants::new(&manifest, &permissions))
        .with_bus(bus.clone())
        .with_net(plugin, net_backend)
        .with_services(plugin, services)
        .with_commands(plugin, commands);
    host = match kind {
        Instance::Node => host,
        Instance::Catalog => host.for_catalog(),
        Instance::Palette => host.for_palette(),
    };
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

fn serve(plugin: &mut TestPlugin<HostServices>, service: &str) -> u64 {
    let HostResponse::Pending { id } = call(plugin, &HostRequest::Serve { service }) else {
        panic!("serve {service} must answer Pending");
    };
    id
}

fn request_result(serve_id: u64, req_id: u64, bytes: &[u8]) -> CallResult {
    let value = ServiceRequest {
        id: req_id,
        request: bytes.to_vec(),
    };
    CallResult {
        id: serve_id,
        outcome: Ok(value.encode().unwrap()),
    }
}

fn failed(message: &str) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: message.into(),
    }
}

fn bus_with_providers() -> Bus {
    let bus = Bus::new();
    let _unmet = bus.install_services(PROVIDER, provider_services());
    let _unmet = bus.install_services(
        OTHER,
        Services {
            provides: vec![Provided {
                name: SEARCH_SERVICE.into(),
                version: Version::parse(SEARCH_VERSION).unwrap(),
            }],
            needs: Vec::new(),
        },
    );
    let _unmet = bus.install_services(CALLER, caller_services(SEARCH_SERVICE));
    bus
}

#[test]
fn providers_lists_palette_search_and_ask_providers_in_id_order() {
    let bus = bus_with_providers();
    let version = Version::parse("0.1.0").unwrap();
    assert_eq!(
        bus.providers(SEARCH_SERVICE),
        [
            Provider {
                plugin: PROVIDER.into(),
                version,
            },
            Provider {
                plugin: OTHER.into(),
                version,
            },
        ],
        "both search providers in id order"
    );
    assert_eq!(
        bus.providers(ASK_SERVICE),
        [Provider {
            plugin: PROVIDER.into(),
            version: Version::parse(ASK_VERSION).unwrap(),
        }],
        "only the Ask provider"
    );
}

fn respond(plugin: &mut TestPlugin<HostServices>, request: u64, response: &[u8]) {
    assert_eq!(
        call(plugin, &HostRequest::Respond { request, response }),
        HostResponse::Done,
        "respond to request {request}"
    );
}

#[test]
fn the_app_calls_palette_search_and_ask_by_plugin_id() {
    let bus = bus_with_providers();
    let (mut palette, link) = instance(&bus, PROVIDER, provider_services(), Instance::Palette);
    let search_serve = serve(&mut palette, SEARCH_SERVICE);
    let ask_serve = serve(&mut palette, ASK_SERVICE);

    let search_reply = bus
        .call_palette(
            PROVIDER,
            SEARCH_SERVICE,
            b"btc".to_vec(),
            Licence::default(),
        )
        .unwrap();
    let ask_reply = bus
        .call_palette(PROVIDER, ASK_SERVICE, b"why?".to_vec(), Licence::default())
        .unwrap();
    assert!(!link.has_results(), "requests wait for delivery");

    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [
            request_result(search_serve, 0, b"btc"),
            request_result(ask_serve, 1, b"why?"),
        ],
        "each request reaches its own serve call"
    );
    respond(&mut palette, 0, b"rows");
    respond(&mut palette, 1, b"answer");
    assert_eq!(search_reply.take(), None, "answers wait for delivery");

    deliver_all(&bus);
    assert_eq!(
        search_reply.take(),
        Some(Ok(Delivered {
            message: b"rows".to_vec(),
            licence: Licence::default(),
        })),
        "search answer delivered"
    );
    assert_eq!(
        ask_reply.take(),
        Some(Ok(Delivered {
            message: b"answer".to_vec(),
            licence: Licence::default(),
        })),
        "ask answer delivered"
    );
    assert_eq!(search_reply.take(), None, "reply is taken once");
}

#[test]
fn node_catalog_and_palette_routing_are_isolated() {
    let bus = bus_with_providers();
    let (mut node, node_link) = instance(&bus, PROVIDER, provider_services(), Instance::Node);
    let (mut catalog, catalog_link) =
        instance(&bus, PROVIDER, provider_services(), Instance::Catalog);
    let (mut palette, palette_link) =
        instance(&bus, PROVIDER, provider_services(), Instance::Palette);
    let (mut caller, caller_link) = instance(
        &bus,
        CALLER,
        caller_services(SEARCH_SERVICE),
        Instance::Node,
    );

    let node_serve = serve(&mut node, SEARCH_SERVICE);
    let catalog_serve = serve(&mut catalog, CATALOG_SERVICE);
    let palette_serve = serve(&mut palette, SEARCH_SERVICE);

    let palette_reply = bus
        .call_palette(
            PROVIDER,
            SEARCH_SERVICE,
            b"from-palette".to_vec(),
            Licence::default(),
        )
        .unwrap();
    let catalog_reply = bus
        .call_catalog(PROVIDER, CATALOG_SERVICE, b"from-catalog".to_vec())
        .unwrap();
    assert_eq!(
        call(
            &mut caller,
            &HostRequest::CallService {
                service: SEARCH_SERVICE,
                request: b"from-plugin",
            },
        ),
        HostResponse::Pending { id: 0 },
        "plugin call accepted"
    );

    deliver_all(&bus);
    assert_eq!(
        node_link.take_results(),
        [request_result(node_serve, 0, b"from-plugin")],
        "plugin call reaches node only"
    );
    assert_eq!(
        catalog_link.take_results(),
        [request_result(catalog_serve, 0, b"from-catalog")],
        "catalog call reaches catalog only"
    );
    assert_eq!(
        palette_link.take_results(),
        [request_result(palette_serve, 0, b"from-palette")],
        "palette call reaches palette instance only"
    );
    assert_eq!(palette_reply.take(), None, "palette hasn't answered");
    assert_eq!(catalog_reply.take(), None, "catalog hasn't answered");
    assert!(!caller_link.has_results(), "node hasn't answered");
}

#[test]
fn a_plugins_service_call_never_routes_to_a_palette_instance() {
    let bus = Bus::new();
    let _unmet = bus.install_services(PROVIDER, provider_services());
    let _unmet = bus.install_services("test.ask-caller", caller_services(ASK_SERVICE));
    let _unmet = bus.install_services(CALLER, caller_services(SEARCH_SERVICE));

    let (mut palette, palette_link) =
        instance(&bus, PROVIDER, provider_services(), Instance::Palette);
    let _search = serve(&mut palette, SEARCH_SERVICE);
    let _ask = serve(&mut palette, ASK_SERVICE);

    let (mut search_caller, search_caller_link) = instance(
        &bus,
        CALLER,
        caller_services(SEARCH_SERVICE),
        Instance::Node,
    );
    let (mut ask_caller, ask_caller_link) = instance(
        &bus,
        "test.ask-caller",
        caller_services(ASK_SERVICE),
        Instance::Node,
    );
    call(
        &mut search_caller,
        &HostRequest::CallService {
            service: SEARCH_SERVICE,
            request: b"q",
        },
    );
    call(
        &mut ask_caller,
        &HostRequest::CallService {
            service: ASK_SERVICE,
            request: b"q",
        },
    );
    deliver_all(&bus);

    assert!(
        !palette_link.has_results(),
        "neither plugin service call reaches the palette instance"
    );
    assert_eq!(
        search_caller_link.take_results(),
        [CallResult {
            id: 0,
            outcome: Err(failed(
                "no node of `test.assistant` serves `palette.search`"
            )),
        }],
        "search call fails because no node serves it"
    );
    assert_eq!(
        ask_caller_link.take_results(),
        [CallResult {
            id: 0,
            outcome: Err(failed("no node of `test.assistant` serves `palette.ask`")),
        }],
        "ask call fails because no node serves it"
    );
}

#[test]
fn call_palette_fails_when_only_a_node_or_catalog_serves() {
    let bus = bus_with_providers();
    let (mut node, node_link) = instance(&bus, PROVIDER, provider_services(), Instance::Node);
    let (mut catalog, catalog_link) =
        instance(&bus, PROVIDER, provider_services(), Instance::Catalog);
    let _node_serve = serve(&mut node, SEARCH_SERVICE);
    let _catalog_serve = serve(&mut catalog, SEARCH_SERVICE);

    let reply = bus
        .call_palette(PROVIDER, SEARCH_SERVICE, b"q".to_vec(), Licence::default())
        .unwrap();
    deliver_all(&bus);

    assert!(!node_link.has_results(), "node doesn't take call_palette");
    assert!(
        !catalog_link.has_results(),
        "catalog doesn't take call_palette"
    );
    assert_eq!(
        reply.take(),
        Some(Err(failed(
            "no palette instance of `test.assistant` serves `palette.search`"
        ))),
        "reports missing palette instance"
    );
}

#[test]
fn a_dropped_palette_reply_drops_its_request_and_answer() {
    let bus = bus_with_providers();
    let (mut palette, link) = instance(&bus, PROVIDER, provider_services(), Instance::Palette);
    let serve_id = serve(&mut palette, SEARCH_SERVICE);
    let send = |bytes: &[u8]| {
        bus.call_palette(PROVIDER, SEARCH_SERVICE, bytes.to_vec(), Licence::default())
            .unwrap()
    };

    drop(send(b"gone"));
    let kept = send(b"kept");
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [request_result(serve_id, 0, b"kept")],
        "dropped reply's request isn't delivered"
    );

    let late = send(b"late");
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [request_result(serve_id, 1, b"late")],
        "second request delivered"
    );
    drop(late);
    respond(&mut palette, 1, b"ignored");
    respond(&mut palette, 0, b"rows");
    deliver_all(&bus);
    assert!(
        kept.take().is_some_and(|answer| answer.is_ok()),
        "kept reply gets its answer"
    );
}

#[test]
fn a_palette_instance_refuses_bus_commands_measure_and_shell_calls() {
    let bus = bus_with_providers();
    let (mut palette, link) = instance(&bus, PROVIDER, provider_services(), Instance::Palette);
    assert!(link.is_palette(), "link is palette");
    assert!(!link.is_catalog(), "not catalog");

    let refused_bus = HostResponse::Error(HostError {
        kind: ErrorKind::Denied,
        message: "a palette instance serves the app and takes no other part in the bus".into(),
    });
    let calls = [
        HostRequest::Publish {
            topic: "alert",
            message: b"leak",
        },
        HostRequest::Subscribe { topic: "alert" },
        HostRequest::CallService {
            service: "greeting",
            request: b"hi",
        },
        HostRequest::HandleCommands,
    ];
    for request in &calls {
        assert_eq!(
            call(&mut palette, request),
            refused_bus,
            "palette refuses {request:?} even with grants, services and commands"
        );
    }
    assert_eq!(
        call(&mut palette, &HostRequest::WriteClipboard { text: "typed" }),
        HostResponse::Error(HostError {
            kind: ErrorKind::Denied,
            message: "a palette instance may not write the clipboard".into(),
        })
    );

    let measure = HostRequest::MeasureText(Run {
        content: "hi",
        font: Font::Token(FontToken::Ui),
        size: 12.0,
        weight: Weight::Token(WeightToken::Text),
    });
    for request in [measure, HostRequest::Shell(ShellCall::OpenWindow)] {
        assert!(
            matches!(
                call(&mut palette, &request),
                HostResponse::Error(HostError {
                    kind: ErrorKind::Denied,
                    ..
                })
            ),
            "refused: {request:?}"
        );
    }
}

#[test]
fn a_palette_instance_drops_bus_clipboard_files_and_read_graph_grants() {
    let permissions = all_permissions();
    let manifest = Manifest {
        id: PROVIDER.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.clone(),
        name: None,
        icon: None,
    };
    let host = HostServices::new(Logs::new(), Grants::new(&manifest, &permissions)).for_palette();
    let refused = [
        Permission::Clipboard,
        Permission::FilesPick,
        Permission::ReadGraph,
        Permission::Bus {
            publish: vec!["alert".into()],
            subscribe: Vec::new(),
        },
    ];
    for permission in refused {
        assert!(
            !host.grants().allows(&permission),
            "stripped: {permission:?}"
        );
    }
    let kept = [
        Permission::Net(vec!["api.example.com".into()]),
        Permission::Storage,
        Permission::Secrets(vec!["api_key".into()]),
    ];
    for permission in kept {
        assert!(host.grants().allows(&permission), "kept: {permission:?}");
    }
}

fn http_ask() -> HostRequest<'static> {
    HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/ask",
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    }
}

fn palette_with_http(bus: &Bus) -> (TestPlugin<HostServices>, NodeLink) {
    let net = Rc::new(RefCell::new(CannedNet::new()));
    net.borrow_mut().respond(
        "https://api.example.com/ask",
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"ok".to_vec(),
        }),
    );
    instance_with_net(bus, PROVIDER, provider_services(), Instance::Palette, &net)
}

#[test]
fn an_ask_export_restriction_joins_the_record_without_blocking_network() {
    let bus = bus_with_providers();
    let (mut palette, link) = palette_with_http(&bus);
    let ask_serve = serve(&mut palette, ASK_SERVICE);
    assert!(
        matches!(
            call(&mut palette, &http_ask()),
            HostResponse::Pending { .. }
        ),
        "network allowed initially"
    );
    link.take_results();

    let no_export = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let reply = bus
        .call_palette(PROVIDER, ASK_SERVICE, b"q1".to_vec(), no_export)
        .unwrap();
    deliver_all(&bus);
    assert_eq!(link.received_licence(), no_export, "record updated");
    assert_eq!(
        link.take_results(),
        [request_result(ask_serve, 0, b"q1")],
        "ask request delivered"
    );
    assert!(
        matches!(
            call(&mut palette, &http_ask()),
            HostResponse::Pending { .. }
        ),
        "redistribution still allowed"
    );
    link.take_results();
    respond(&mut palette, 0, b"a1");
    deliver_all(&bus);
    assert_eq!(
        reply.take(),
        Some(Ok(Delivered {
            message: b"a1".to_vec(),
            licence: no_export,
        })),
        "answer carries export restriction"
    );
}

#[test]
fn an_ask_redistribution_restriction_blocks_network_and_persists_across_requests() {
    let bus = bus_with_providers();
    let (mut palette, link) = palette_with_http(&bus);
    let search_serve = serve(&mut palette, SEARCH_SERVICE);
    let _ask_serve = serve(&mut palette, ASK_SERVICE);

    let no_export = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Allowed,
    };
    let no_redistribute = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    let both_forbidden = Licence {
        export: LicenceRule::Forbidden,
        redistribute: LicenceRule::Forbidden,
    };

    let _first = bus
        .call_palette(PROVIDER, ASK_SERVICE, b"q1".to_vec(), no_export)
        .unwrap();
    let second = bus
        .call_palette(PROVIDER, ASK_SERVICE, b"q2".to_vec(), no_redistribute)
        .unwrap();
    deliver_all(&bus);
    link.take_results();
    assert_eq!(link.received_licence(), both_forbidden, "accumulated");
    assert_eq!(
        call(&mut palette, &http_ask()),
        HostResponse::Error(HostError {
            kind: ErrorKind::Denied,
            message: "the node has read rows whose licence forbids sending them outside the app"
                .into(),
        }),
        "network refused once redistribution is forbidden"
    );
    respond(&mut palette, 1, b"a2");
    deliver_all(&bus);
    assert_eq!(
        second.take().unwrap().unwrap().licence,
        both_forbidden,
        "ask answer carries accumulated restrictions"
    );

    // A later unrestricted search request does not relax the instance's licence record.
    let search = bus
        .call_palette(PROVIDER, SEARCH_SERVICE, b"q3".to_vec(), Licence::default())
        .unwrap();
    deliver_all(&bus);
    assert_eq!(
        link.take_results(),
        [request_result(search_serve, 2, b"q3")],
        "search delivered"
    );
    assert_eq!(link.received_licence(), both_forbidden, "stays strict");
    respond(&mut palette, 2, b"rows");
    deliver_all(&bus);
    assert_eq!(
        search.take().unwrap().unwrap().licence,
        both_forbidden,
        "later answer still carries the instance's record"
    );
}

#[test]
fn a_catalog_and_a_palette_instance_record_their_refusals_and_a_node_does_not() {
    let manifest = Manifest {
        id: PROVIDER.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![Permission::Storage],
        name: None,
        icon: None,
    };
    for (kind, recorded) in [
        (Instance::Node, false),
        (Instance::Catalog, true),
        (Instance::Palette, true),
    ] {
        let host = HostServices::new(Logs::new(), Grants::new(&manifest, &[]));
        let host = match kind {
            Instance::Node => host,
            Instance::Catalog => host.for_catalog(),
            Instance::Palette => host.for_palette(),
        };
        assert!(!host.grant_check().allows(&Permission::Storage));
        let expected: &[Permission] = if recorded {
            &[Permission::Storage]
        } else {
            &[]
        };
        assert_eq!(host.link().inbox().refused_permissions(), expected);
    }
}
