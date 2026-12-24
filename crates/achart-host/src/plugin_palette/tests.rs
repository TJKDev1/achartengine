use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::palette::{SEARCH_SERVICE, SEARCH_VERSION};
use achart_abi::services::{Provided, Services};
use achart_abi::{
    ABI_VERSION, CallResult, ErrorKind, HostError, HostRequest, HostResponse, HttpMethod,
    HttpResponse, LogLevel, Request, Response,
};
use achart_core::{
    ColumnSpec, ColumnType, Licence, LicenceRule, NodeError, Rng, Schema, Timestamp,
};
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::PluginPalette;
use crate::link::Caller;
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    Bus, CannedNet, Grants, HostServices, Limits, LogAuthor, LogLine, Logs, NetBackend, NodeLink,
    Plugin, Runtime, Version,
};

const FUEL: u64 = 50;

type Palette = PluginPalette<TestPlugin<HostServices>>;

fn bars() -> Schema {
    Schema {
        columns: vec![ColumnSpec::new("close", ColumnType::F64)],
        key: Some(ColumnType::Timestamp),
        tags: Vec::new(),
    }
}

fn no_ports() -> Response {
    Response::Ports {
        inputs: Vec::new(),
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    }
}

fn changes(seed: u64) -> Response {
    Response::Changes {
        outputs: Vec::new(),
        rng: Rng::new(seed),
        update_again: false,
    }
}

fn services(kind: Kind) -> HostServices {
    let manifest = Manifest {
        id: "test.palette".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        ..Manifest::BLANK
    };
    let services = HostServices::new(Logs::new(), Grants::new(&manifest, &[]));
    match kind {
        Kind::Node => services,
        Kind::Catalog => services.for_catalog(),
        Kind::Palette => services.for_palette(),
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Node,
    Catalog,
    Palette,
}

fn plugin(responses: &[Response], services: HostServices) -> TestPlugin<HostServices> {
    let limits = Limits {
        fuel: 100,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let mut plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    plugin.responses = responses.iter().map(|r| r.encode().unwrap()).collect();
    plugin
}

fn open(responses: &[Response]) -> Result<Palette, NodeError> {
    let services = services(Kind::Palette);
    let link = services.link();
    PluginPalette::open(plugin(responses, services), b"settings", FUEL, 3, link)
}

fn requests(palette: &Palette) -> Vec<Request> {
    palette
        .instance
        .plugin
        .requests
        .iter()
        .map(|r| Request::decode(r).unwrap())
        .collect()
}

fn error(message: &str) -> NodeError {
    NodeError {
        message: message.into(),
    }
}

#[test]
fn open_sends_init_palette_directly_with_no_init_probe() {
    let palette = open(&[no_ports()]).unwrap();
    assert_eq!(
        requests(&palette),
        [Request::InitPalette {
            abi_version: ABI_VERSION,
            settings: b"settings".to_vec(),
        }],
        "only InitPalette, no probing Init"
    );
    assert!(palette.link().is_palette(), "link is marked as a palette");
    assert!(!palette.link().is_catalog(), "not a catalog");
    assert!(!palette.has_work(), "nothing waits for a new instance");
}

#[test]
fn open_refuses_services_that_arent_for_a_palette() {
    for (case, kind) in [("node", Kind::Node), ("catalog", Kind::Catalog)] {
        let services = services(kind);
        let link = services.link();
        let refused =
            PluginPalette::open(plugin(&[no_ports()], services), b"settings", FUEL, 3, link)
                .unwrap_err();
        assert_eq!(
            refused,
            error("a palette instance's services come from HostServices::for_palette"),
            "{case}"
        );
    }
}

#[test]
fn a_palettes_services_cant_run_a_node_or_catalog() {
    let node_services = services(Kind::Palette);
    let node_link = node_services.link();
    let refused_node = crate::PluginNode::new(
        plugin(&[no_ports()], node_services),
        Role::Compute,
        b"settings",
        FUEL,
        node_link,
    )
    .unwrap_err();
    assert_eq!(
        refused_node,
        error("a palette instance's services can't run a node; run it as a palette instance"),
        "PluginNode refuses palette link"
    );

    let catalog_services = services(Kind::Palette);
    let catalog_link = catalog_services.link();
    let refused_catalog = crate::PluginCatalog::open(
        plugin(&[no_ports()], catalog_services),
        b"settings",
        FUEL,
        3,
        catalog_link,
    )
    .unwrap_err();
    assert_eq!(
        refused_catalog,
        error("a catalog's services come from HostServices::for_catalog"),
        "PluginCatalog refuses palette link"
    );
}

#[test]
fn open_fails_unless_init_palette_answers_with_no_ports() {
    let with_input = Response::Ports {
        inputs: vec![bars()],
        outputs: Vec::new(),
        optional_inputs: Vec::new(),
    };
    let with_output = Response::Ports {
        inputs: Vec::new(),
        outputs: vec![bars()],
        optional_inputs: Vec::new(),
    };
    let cases = [
        (
            "no palette provider",
            vec![Response::Error("the plugin has no palette provider".into())],
            "the plugin has no palette provider",
        ),
        (
            "declared input port",
            vec![with_input],
            "a palette instance has no ports, but the plugin declared some",
        ),
        (
            "declared output port",
            vec![with_output],
            "a palette instance has no ports, but the plugin declared some",
        ),
        (
            "answered with outputs",
            vec![Response::Outputs(Vec::new())],
            "the plugin answered InitPalette with something other than no ports",
        ),
        (
            "answered with changes",
            vec![changes(0)],
            "the plugin answered InitPalette with something other than no ports",
        ),
        (
            "trapped in InitPalette",
            Vec::new(),
            "plugin trapped: no response left",
        ),
    ];
    for (case, responses, message) in cases {
        assert_eq!(open(&responses).unwrap_err(), error(message), "{case}");
    }
}

#[test]
fn updates_carry_the_time_and_the_generator_and_start_over_once() {
    let mut palette = open(&[no_ports(), changes(8), changes(9)]).unwrap();
    palette.update(Timestamp(40)).unwrap();
    palette.update(Timestamp(41)).unwrap();
    let updates: Vec<(Timestamp, bool, Rng)> = requests(&palette)
        .into_iter()
        .filter_map(|request| {
            let Request::Update {
                now,
                starting_over,
                rng,
                inputs,
                ..
            } = request
            else {
                return None;
            };
            assert_eq!(
                inputs,
                Vec::<Vec<_>>::new(),
                "a palette instance has no inputs"
            );
            Some((now, starting_over, rng))
        })
        .collect();
    assert_eq!(
        updates,
        [
            (Timestamp(40), true, Rng::new(3)),
            (Timestamp(41), false, Rng::new(8)),
        ],
        "the host's seed first, then the generator the plugin sent back"
    );
}

#[test]
fn a_failed_update_fails_the_pending_requests_and_every_later_update() {
    let mut palette = open(&[no_ports()]).unwrap();
    let app = NodeLink::default();
    let inbox = palette.link().inbox();
    inbox.open_stream(0);
    app.inbox().expect(5);
    let caller = Caller::Node {
        inbox: app.inbox().downgrade(),
        id: 5,
    };
    inbox
        .push_request(0, b"search", Licence::default(), caller)
        .unwrap();
    assert!(palette.has_work(), "a request waits");
    let trapped = error("plugin trapped: no response left");
    assert_eq!(
        palette.update(Timestamp(1)),
        Err(trapped.clone()),
        "update fails with trap"
    );
    assert_eq!(
        app.take_results(),
        [CallResult {
            id: 5,
            outcome: Err(HostError {
                kind: ErrorKind::Failed,
                message: "the palette instance failed: plugin trapped: no response left".into(),
            }),
        }],
        "the pending request fails with why"
    );
    assert!(!palette.has_work(), "a failed instance waits for nothing");
    assert_eq!(
        palette.update(Timestamp(2)),
        Err(trapped),
        "a later update fails the same way without calling the plugin"
    );
    assert_eq!(
        requests(&palette).len(),
        2,
        "InitPalette and one Update only"
    );
}

#[test]
fn an_update_must_answer_with_changes_for_no_outputs() {
    let with_outputs = Response::Changes {
        outputs: vec![Vec::new()],
        rng: Rng::new(0),
        update_again: false,
    };
    let cases = [
        (
            with_outputs,
            "a palette instance has no outputs, but the plugin answered with changes",
        ),
        (Response::Error("bad query".into()), "bad query"),
        (
            no_ports(),
            "the plugin answered Update with something other than changes",
        ),
    ];
    for (response, message) in cases {
        let mut palette = open(&[no_ports(), response]).unwrap();
        assert_eq!(
            palette.update(Timestamp(1)),
            Err(error(message)),
            "expected {message}"
        );
    }
}

#[test]
fn updates_run_on_the_palettes_fuel() {
    let mut palette = open(&[no_ports(), changes(1)]).unwrap();
    palette.update(Timestamp(1)).unwrap();
    // `alloc`, `call` and `free` cost one fuel each on the test plugin.
    assert_eq!(
        palette.instance.plugin.fuel(),
        Ok(FUEL - 3),
        "update spent fuel from the palette budget"
    );
}

fn http_call_bytes() -> Vec<u8> {
    HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/ok",
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    }
    .encode()
    .unwrap()
}

fn net_palette_services() -> HostServices {
    let net = Rc::new(RefCell::new(CannedNet::new()));
    net.borrow_mut().respond(
        "https://api.example.com/ok",
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        }),
    );
    let perm = Permission::Net(vec!["api.example.com".into()]);
    let manifest = Manifest {
        id: "test.palette".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![perm.clone()],
        ..Manifest::BLANK
    };
    let backend: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<CannedNet>>::clone(&net);
    HostServices::new(Logs::new(), Grants::new(&manifest, &[perm]))
        .with_net("test.palette", backend)
        .for_palette()
}

#[test]
fn open_and_update_lend_licence_during_calls_and_clear_it_after() {
    let services = net_palette_services();
    let link = services.link();
    let http = http_call_bytes();
    let mut test_plugin = plugin(&[no_ports(), changes(1), changes(2)], services);
    test_plugin.host_calls.push_back(vec![http.clone()]);
    test_plugin.host_calls.push_back(vec![http.clone()]);
    test_plugin.host_calls.push_back(vec![http]);

    let mut palette = PluginPalette::open(test_plugin, b"", FUEL, 1, link).unwrap();
    assert_eq!(
        palette.link().read_licence().get(),
        None,
        "read licence cleared after InitPalette"
    );
    assert!(
        matches!(
            HostResponse::decode(&palette.instance.plugin.host_answers[0]).unwrap(),
            HostResponse::Pending { .. }
        ),
        "InitPalette lent a licence allowing network"
    );

    palette.update(Timestamp(1)).unwrap();
    assert_eq!(
        palette.link().read_licence().get(),
        None,
        "read licence cleared after Update"
    );
    assert!(
        matches!(
            HostResponse::decode(&palette.instance.plugin.host_answers[1]).unwrap(),
            HostResponse::Pending { .. }
        ),
        "first Update lent a licence allowing network"
    );

    let inbox = palette.link().inbox();
    inbox.open_stream(99);
    let caller = Caller::Node {
        inbox: NodeLink::default().inbox().downgrade(),
        id: 0,
    };
    let restricted = Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    };
    inbox.push_request(99, b"ask", restricted, caller).unwrap();
    palette.update(Timestamp(2)).unwrap();
    assert!(
        matches!(
            HostResponse::decode(&palette.instance.plugin.host_answers[2]).unwrap(),
            HostResponse::Error(HostError {
                kind: ErrorKind::Denied,
                ..
            })
        ),
        "Update refused network once received licence forbade redistribution"
    );
}

#[test]
fn a_failed_open_closes_serve_streams_registered_during_init_palette() {
    let bus = Bus::new();
    let declared = Services {
        provides: vec![Provided {
            name: SEARCH_SERVICE.into(),
            version: Version::parse(SEARCH_VERSION).unwrap(),
        }],
        needs: Vec::new(),
    };
    let _unmet = bus.install_services("test.palette", declared.clone());
    let manifest = Manifest {
        id: "test.palette".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        ..Manifest::BLANK
    };
    let host_services = HostServices::new(Logs::new(), Grants::new(&manifest, &[]))
        .with_bus(bus.clone())
        .with_services("test.palette", declared)
        .for_palette();
    let link = host_services.link();
    let serve = HostRequest::Serve {
        service: SEARCH_SERVICE,
    }
    .encode()
    .unwrap();
    // Register a Serve stream during InitPalette, then fail open by returning an error.
    let mut test_plugin = plugin(&[Response::Error("init aborted".into())], host_services);
    test_plugin.host_calls.push_back(vec![serve]);

    let err = PluginPalette::open(test_plugin, b"", FUEL, 1, link.clone()).unwrap_err();
    assert_eq!(err, error("init aborted"), "open reports InitPalette error");
    assert!(
        !link.inbox().is_serving(0),
        "failed open closes the Serve stream even while the link stays alive"
    );

    let reply = bus
        .call_palette(
            "test.palette",
            SEARCH_SERVICE,
            b"q".to_vec(),
            Licence::default(),
        )
        .unwrap();
    let _unreached = bus.deliver();
    assert!(
        matches!(
            reply.take(),
            Some(Err(HostError {
                kind: ErrorKind::Failed,
                ..
            }))
        ),
        "bus does not route requests to a failed open's Serve stream"
    );
}

#[test]
fn palette_logs_carry_the_step_time_during_update_and_none_during_open() {
    let manifest = Manifest {
        id: "test.palette".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: Vec::new(),
        ..Manifest::BLANK
    };
    let logs = Logs::new();
    let services = HostServices::new(logs.clone(), Grants::new(&manifest, &[])).for_palette();
    let link = services.link();
    let mut test_plugin = plugin(&[no_ports(), changes(1)], services);
    let log = |message| {
        HostRequest::Log {
            level: LogLevel::Info,
            message,
        }
        .encode()
        .unwrap()
    };
    test_plugin.host_calls = [
        vec![log("init-palette")],
        vec![log("update-50")],
        vec![log("before-trap")],
    ]
    .into();
    let mut palette = PluginPalette::open(test_plugin, b"", FUEL, 3, link.clone()).unwrap();
    assert_eq!(link.step_time(), None, "open leaves no step time");
    palette.update(Timestamp(50)).unwrap();
    assert_eq!(link.step_time(), None, "update clears its step time");
    assert!(
        palette.update(Timestamp(51)).is_err(),
        "no response left traps"
    );
    assert_eq!(link.step_time(), None, "trapping update clears step time");

    let entry = |message: &str, step| LogLine {
        level: LogLevel::Info,
        message: message.into(),
        step,
        written_at: None,
        author: LogAuthor::Plugin,
        trial: None,
        source: None,
    };
    assert_eq!(
        logs.take(),
        [
            entry("init-palette", None),
            entry("update-50", Some(Timestamp(50))),
            entry("before-trap", Some(Timestamp(51))),
            LogLine {
                level: LogLevel::Error,
                author: LogAuthor::Host,
                ..entry("Stopped: crashed", None)
            },
        ]
    );
}
