use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{
    CallResult, CallValue, ErrorKind, HostError, HostRequest, HostResponse, HttpMethod,
    HttpResponse,
};
use achart_core::{Licence, LicenceRule};
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{HostServices, Logs};
use crate::test_runtime::{TestPlugin, TestRuntime};
use crate::{
    CannedNet, Grants, Limits, NetBackend, NodeLink, Plugin, Region, Runtime, copy_in, copy_out,
};

pub(super) const PLUGIN: &str = "test.feed";

/// Grants `net` for `hosts`, as the manifest asks and the user approves.
pub(super) fn net_grants(hosts: &[&str]) -> Grants {
    let net = Permission::Net(hosts.iter().map(ToString::to_string).collect());
    let manifest = Manifest {
        id: PLUGIN.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![net.clone()],
        name: None,
        icon: None,
    };
    Grants::new(&manifest, &[net])
}

/// A plugin granted `net` for `hosts`, whose requests go to `backend`, and its node's link.
pub(super) fn plugin_sending_to(
    hosts: &[&str],
    backend: &Rc<RefCell<CannedNet>>,
) -> (TestPlugin<HostServices>, NodeLink) {
    let backend: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<CannedNet>>::clone(backend);
    let services = HostServices::new(Logs::new(), net_grants(hosts)).with_net(PLUGIN, backend);
    plugin_with(services)
}

/// A plugin whose host calls `services` answer, and its node's link. The link lends the
/// services a licence that allows everything, as a node does while its plugin handles Init.
pub(super) fn plugin_with(services: HostServices) -> (TestPlugin<HostServices>, NodeLink) {
    let link = services.link();
    link.read_licence().set(Some(Licence::default()));
    let limits = Limits {
        fuel: 1000,
        memory_bytes: 2 * 64 * 1024,
        deadline_ticks: None,
    };
    let plugin = TestRuntime.instantiate(&(), limits, services).unwrap();
    (plugin, link)
}

pub(super) fn canned() -> Rc<RefCell<CannedNet>> {
    Rc::new(RefCell::new(CannedNet::new()))
}

/// Makes the host call `request` and returns the host's answer.
pub(super) fn call(
    plugin: &mut TestPlugin<HostServices>,
    request: &HostRequest<'_>,
) -> HostResponse {
    let region = copy_in(plugin, &request.encode().unwrap()).unwrap();
    let results = plugin
        .call("ask_host", &[region.ptr.into(), region.len.into()])
        .unwrap();
    let answer = copy_out(plugin, Region::unpack(results[0])).unwrap();
    HostResponse::decode(&answer).unwrap()
}

fn get(url: &str) -> HostRequest<'_> {
    HostRequest::Http {
        method: HttpMethod::Get,
        url,
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    }
}

pub(super) fn refused(kind: ErrorKind, message: &str) -> HostResponse {
    HostResponse::Error(HostError {
        kind,
        message: message.into(),
    })
}

fn response(body: &[u8]) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_vec(),
    }
}

#[test]
fn a_request_answers_pending_and_its_response_reaches_the_node() {
    let backend = canned();
    backend
        .borrow_mut()
        .respond("https://api.example.com/orders", Ok(response(b"[]")));
    let (mut plugin, link) = plugin_sending_to(&["api.example.com"], &backend);
    let request = HostRequest::Http {
        method: HttpMethod::Post,
        url: "https://api.example.com/orders",
        headers: vec![("Content-Type", "application/json"), ("x-id", "7")],
        body: b"{}",
        secrets: Vec::new(),
    };
    assert_eq!(call(&mut plugin, &request), HostResponse::Pending { id: 0 });
    assert_eq!(
        link.take_results(),
        [CallResult {
            id: 0,
            outcome: Ok(response(b"[]").encode().unwrap()),
        }]
    );
    let sent = backend.borrow().sent().to_vec();
    let [(plugin_id, sent)] = sent.as_slice() else {
        panic!("one request was sent, not {sent:?}");
    };
    assert_eq!(plugin_id, PLUGIN, "the backend gets the plugin's id");
    assert_eq!(sent.method, HttpMethod::Post);
    assert_eq!(sent.url.to_string(), "https://api.example.com/orders");
    assert_eq!(
        sent.headers,
        [
            (
                String::from("Content-Type"),
                String::from("application/json")
            ),
            (String::from("x-id"), String::from("7")),
        ],
        "as the plugin wrote them"
    );
    assert_eq!(sent.body, b"{}");
}

#[test]
fn a_request_needs_net_for_its_host_and_port() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["api.example.com", "localhost:3000"], &backend);
    let denied = |host: &str| {
        refused(
            ErrorKind::Denied,
            &alloc::format!("the plugin wasn't granted the net permission for {host}"),
        )
    };
    let cases = [
        ("https://evil.com/", denied("evil.com")),
        (
            "https://www.api.example.com/",
            denied("www.api.example.com"),
        ),
        (
            "https://api.example.com:8443/",
            denied("api.example.com:8443"),
        ),
        ("http://localhost/", denied("localhost")),
        ("http://localhost:3001/", denied("localhost:3001")),
        ("https://localhost:3000/", HostResponse::Pending { id: 0 }),
        ("http://localhost:3000/", HostResponse::Pending { id: 1 }),
        (
            "https://API.example.com:443/a",
            HostResponse::Pending { id: 2 },
        ),
    ];
    for (url, answer) in cases {
        assert_eq!(call(&mut plugin, &get(url)), answer, "{url}");
    }
    assert_eq!(
        link.take_results().len(),
        3,
        "only the allowed requests were sent"
    );
    let (mut plugin, _link) =
        plugin_with(HostServices::new(Logs::new(), Grants::default()).with_net(PLUGIN, canned()));
    assert_eq!(
        call(&mut plugin, &get("https://api.example.com/")),
        denied("api.example.com"),
        "without net at all"
    );
}

#[test]
fn plain_http_reaches_only_localhost() {
    let backend = canned();
    let (mut plugin, _link) = plugin_sending_to(&["example.com", "127.0.0.1", "[::1]"], &backend);
    assert_eq!(
        call(&mut plugin, &get("http://example.com/")),
        refused(
            ErrorKind::Denied,
            "plain http may only reach localhost, not example.com; use https"
        ),
        "even when net names the host"
    );
    for url in ["http://127.0.0.1/", "http://[::1]/"] {
        assert!(
            matches!(call(&mut plugin, &get(url)), HostResponse::Pending { .. }),
            "{url}"
        );
    }
}

#[test]
fn a_malformed_request_is_refused_before_the_backend_sees_it() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["example.com"], &backend);
    let cases = [
        (
            get("https://user@example.com/"),
            "a URL can't hold a user name or password",
        ),
        (
            HostRequest::Http {
                method: HttpMethod::Get,
                url: "https://example.com/",
                headers: vec![("host", "evil.com")],
                body: &[],
                secrets: Vec::new(),
            },
            "the host sets the host header itself",
        ),
        (
            HostRequest::Http {
                method: HttpMethod::Head,
                url: "https://example.com/",
                headers: Vec::new(),
                body: b"x",
                secrets: Vec::new(),
            },
            "a HEAD request can't have a body",
        ),
        (
            HostRequest::Http {
                method: HttpMethod::Get,
                url: "https://example.com/",
                headers: Vec::new(),
                body: b"x",
                secrets: Vec::new(),
            },
            "a GET request can't have a body",
        ),
    ];
    for (request, reason) in cases {
        assert_eq!(
            call(&mut plugin, &request),
            refused(ErrorKind::Malformed, reason),
            "{request:?}"
        );
    }
    assert!(!link.has_results());
    assert!(backend.borrow().sent().is_empty(), "nothing was sent");
    let delete = HostRequest::Http {
        method: HttpMethod::Delete,
        url: "https://example.com/",
        headers: Vec::new(),
        body: b"x",
        secrets: Vec::new(),
    };
    assert_eq!(
        call(&mut plugin, &delete),
        HostResponse::Pending { id: 0 },
        "a DELETE may have a body, and the refused calls took no id"
    );
}

#[test]
fn a_denied_host_is_refused_before_its_headers_are_checked() {
    let (mut plugin, _link) = plugin_sending_to(&["example.com"], &canned());
    let request = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://evil.com/",
        headers: vec![("host", "example.com")],
        body: &[],
        secrets: Vec::new(),
    };
    assert_eq!(
        call(&mut plugin, &request),
        refused(
            ErrorKind::Denied,
            "the plugin wasn't granted the net permission for evil.com"
        )
    );
}

#[test]
fn a_request_needs_a_read_licence_that_allows_redistribution() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["example.com"], &backend);
    let forbidden = refused(
        ErrorKind::Denied,
        "the node has read rows whose licence forbids sending them outside the app",
    );
    let cases = [
        (
            Some(Licence {
                export: LicenceRule::Forbidden,
                redistribute: LicenceRule::Allowed,
            }),
            HostResponse::Pending { id: 0 },
        ),
        (
            Some(Licence {
                export: LicenceRule::Allowed,
                redistribute: LicenceRule::Forbidden,
            }),
            forbidden.clone(),
        ),
        (
            Some(Licence {
                export: LicenceRule::Forbidden,
                redistribute: LicenceRule::Forbidden,
            }),
            forbidden,
        ),
        (
            None,
            refused(
                ErrorKind::Denied,
                "the host can't tell what the node has read outside Init and Update",
            ),
        ),
    ];
    for (licence, answer) in cases {
        link.read_licence().set(licence);
        assert_eq!(
            call(&mut plugin, &get("https://example.com/")),
            answer,
            "{licence:?}"
        );
    }
    assert_eq!(backend.borrow().sent().len(), 1, "only the allowed request");
}

#[test]
fn a_request_fails_without_a_backend_or_while_the_app_holds_it() {
    let (mut plugin, _link) =
        plugin_with(HostServices::new(Logs::new(), net_grants(&["example.com"])));
    assert_eq!(
        call(&mut plugin, &get("https://example.com/")),
        refused(ErrorKind::Failed, "the app gives plugins no network")
    );
    let backend = canned();
    let (mut plugin, _link) = plugin_sending_to(&["example.com"], &backend);
    let _held = backend.borrow_mut();
    assert_eq!(
        call(&mut plugin, &get("https://example.com/")),
        refused(ErrorKind::Failed, "the app is using the network backend")
    );
}

#[test]
fn storage_and_net_calls_share_one_count_of_ids() {
    let backend = canned();
    let storage: Rc<RefCell<dyn crate::StorageBackend>> =
        Rc::new(RefCell::new(crate::MemoryStorage::new(1024)));
    let manifest = Manifest {
        id: PLUGIN.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![
            Permission::Net(vec!["example.com".into()]),
            Permission::Storage,
        ],
        name: None,
        icon: None,
    };
    let grants = Grants::new(&manifest, &manifest.permissions);
    let net: Rc<RefCell<dyn NetBackend>> = backend;
    let services = HostServices::new(Logs::new(), grants)
        .with_storage(PLUGIN, storage)
        .with_net(PLUGIN, net);
    let (mut plugin, _link) = plugin_with(services);
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageKeys),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        call(&mut plugin, &get("https://example.com/")),
        HostResponse::Pending { id: 1 }
    );
    assert_eq!(
        call(&mut plugin, &HostRequest::StorageKeys),
        HostResponse::Pending { id: 2 }
    );
}

#[test]
fn the_services_show_the_plugin_they_send_for() {
    let services = HostServices::new(Logs::new(), Grants::default()).with_net(PLUGIN, canned());
    let shown = alloc::format!("{services:?}");
    assert!(
        shown.contains(r#"net: Some(Backend { plugin: "test.feed", .. })"#),
        "{shown}"
    );
}
