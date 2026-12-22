use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{
    ErrorKind, HostRequest, HostResponse, HttpMethod, KeyForm, MacAlgorithm, MessagePart,
    SecretPlace, SecretUse, Signature, SignatureEncoding, SocketMessage,
};
use achart_core::{Licence, LicenceRule};
use alloc::borrow::ToOwned;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::net_tests::{PLUGIN, call, canned, plugin_with, refused};
use super::{HostServices, Logs};
use crate::test_runtime::TestPlugin;
use crate::{
    CannedNet, CannedSecrets, Grants, NetBackend, NodeLink, Secret, SecretBackend, SecretKind,
    SentMessage,
};

const API: &str = "api.example.com";
const STREAM: &str = "stream.example.com";

/// The plugin's grants: `net` for both hosts, and the secrets `api-key` and `api-secret`.
fn grants() -> Grants {
    let permissions = vec![
        Permission::Net(vec![API.into(), STREAM.into()]),
        Permission::Secrets(vec!["api-key".into(), "api-secret".into()]),
    ];
    let manifest = Manifest {
        id: PLUGIN.into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: permissions.clone(),
        name: None,
        icon: None,
    };
    Grants::new(&manifest, &permissions)
}

/// The user's secrets: the token `api-key` for both hosts, and the signing key `api-secret`,
/// RFC 4231's `Jefe`, for the API's host alone.
fn secrets() -> Rc<dyn SecretBackend> {
    let mut secrets = CannedSecrets::new();
    secrets.set(
        "api-key",
        Secret {
            value: "tok-123".into(),
            kind: SecretKind::Token,
            hosts: vec![API.into(), STREAM.into()],
        },
    );
    secrets.set(
        "api-secret",
        Secret {
            value: "Jefe".into(),
            kind: SecretKind::SigningKey,
            hosts: vec![API.into()],
        },
    );
    Rc::new(secrets)
}

/// A plugin with [`grants`] and [`secrets`], whose calls go to `backend`.
fn plugin(backend: &Rc<RefCell<CannedNet>>) -> (TestPlugin<HostServices>, NodeLink) {
    let net: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<CannedNet>>::clone(backend);
    let services = HostServices::new(Logs::new(), grants())
        .with_net(PLUGIN, net)
        .with_secrets(secrets());
    plugin_with(services)
}

fn insert<'a>(secret: &'a str, place: SecretPlace<'a>) -> SecretUse<'a> {
    SecretUse::Insert { secret, place }
}

/// An HMAC-SHA256 in hex of `message` under `api-secret`, put at `place`.
fn sign<'a>(message: &'a [u8], place: SecretPlace<'a>) -> SecretUse<'a> {
    SecretUse::Sign(Signature {
        key: "api-secret",
        key_form: KeyForm::Utf8,
        algorithm: MacAlgorithm::HmacSha256,
        message: vec![MessagePart::Bytes(message)],
        encoding: SignatureEncoding::LowerHex,
        place,
    })
}

/// RFC 4231's message for `Jefe`, and its HMAC-SHA256.
const JEFE_MESSAGE: &[u8] = b"what do ya want for nothing?";
const JEFE_SHA256: &str = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";

#[test]
fn a_request_reaches_the_backend_with_its_secrets() {
    let backend = canned();
    let (mut plugin, _link) = plugin(&backend);
    let request = HostRequest::Http {
        method: HttpMethod::Post,
        url: "https://api.example.com/v1/order",
        headers: vec![("content-type", "application/json")],
        body: br#"{"key":"$KEY"}"#,
        secrets: vec![
            insert("api-key", SecretPlace::Marker("$KEY")),
            sign(JEFE_MESSAGE, SecretPlace::Header("x-sign")),
        ],
    };
    assert_eq!(call(&mut plugin, &request), HostResponse::Pending { id: 0 });
    let backend = backend.borrow();
    let [(plugin_id, sent)] = backend.sent() else {
        panic!("one request");
    };
    assert_eq!(plugin_id, PLUGIN);
    assert_eq!(
        sent.headers,
        [
            ("content-type".to_owned(), "application/json".to_owned()),
            ("x-sign".to_owned(), JEFE_SHA256.to_owned()),
        ]
    );
    assert_eq!(sent.body, br#"{"key":"tok-123"}"#);
}

#[test]
fn a_refused_use_sends_nothing() {
    let backend = canned();
    let (mut plugin, _link) = plugin(&backend);
    let request = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/v1",
        headers: Vec::new(),
        body: &[],
        secrets: vec![
            insert("api-key", SecretPlace::Header("x-api-key")),
            insert("api-key", SecretPlace::Marker("$KEY")),
        ],
    };
    assert_eq!(
        call(&mut plugin, &request),
        refused(
            ErrorKind::Malformed,
            "an HTTP request has no body to put a secret in"
        ),
        "a GET has no body"
    );
    assert!(backend.borrow().sent().is_empty());
}

#[test]
fn a_connect_takes_secrets_in_its_query_alone() {
    let backend = canned();
    let (mut plugin, _link) = plugin(&backend);
    let connect = |place| HostRequest::Connect {
        url: "wss://stream.example.com/ws",
        protocols: Vec::new(),
        secrets: vec![insert("api-key", place)],
    };
    assert_eq!(
        call(&mut plugin, &connect(SecretPlace::Header("x-api-key"))),
        refused(
            ErrorKind::Malformed,
            "a connect has no header to put a secret in"
        )
    );
    assert_eq!(
        call(&mut plugin, &connect(SecretPlace::Query("key"))),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        backend.borrow_mut().sockets()[0].request.url.to_string(),
        "wss://stream.example.com/ws?key=tok-123"
    );
}

#[test]
fn an_event_stream_takes_secrets_in_a_header_but_not_accept() {
    let backend = canned();
    let (mut plugin, _link) = plugin(&backend);
    let event_stream = |place| HostRequest::EventStream {
        url: "https://stream.example.com/events",
        headers: Vec::new(),
        secrets: vec![insert("api-key", place)],
    };
    assert_eq!(
        call(&mut plugin, &event_stream(SecretPlace::Header("Accept"))),
        refused(
            ErrorKind::Malformed,
            "the host sets an event stream's accept header itself"
        )
    );
    assert_eq!(
        call(&mut plugin, &event_stream(SecretPlace::Marker("$K"))),
        refused(
            ErrorKind::Malformed,
            "an event stream has no body to put a secret in"
        )
    );
    assert_eq!(
        call(
            &mut plugin,
            &event_stream(SecretPlace::Header("authorization"))
        ),
        HostResponse::Pending { id: 0 }
    );
    assert_eq!(
        backend.borrow_mut().event_streams()[0].request.headers,
        [("authorization".to_owned(), "tok-123".to_owned())]
    );
}

/// Opens a WebSocket to `url` as call 0, reports that it opened, and has the node take the
/// Opened event, so the plugin may send.
fn open_socket(
    plugin: &mut TestPlugin<HostServices>,
    link: &NodeLink,
    backend: &Rc<RefCell<CannedNet>>,
    url: &str,
) {
    let connect = HostRequest::Connect {
        url,
        protocols: Vec::new(),
        secrets: Vec::new(),
    };
    assert_eq!(call(plugin, &connect), HostResponse::Pending { id: 0 });
    let mut backend = backend.borrow_mut();
    backend.sockets()[0]
        .events
        .as_mut()
        .unwrap()
        .opened("")
        .unwrap();
    link.take_results();
}

#[test]
fn a_send_fills_its_markers_for_the_connections_host() {
    let backend = canned();
    let (mut plugin, link) = plugin(&backend);
    open_socket(&mut plugin, &link, &backend, "wss://stream.example.com/ws");
    let login = HostRequest::Send {
        id: 0,
        message: SocketMessage::Text(r#"{"op":"auth","key":"$KEY"}"#),
        secrets: vec![insert("api-key", SecretPlace::Marker("$KEY"))],
    };
    assert_eq!(call(&mut plugin, &login), HostResponse::Done);
    let binary = HostRequest::Send {
        id: 0,
        message: SocketMessage::Binary(b"[$K]"),
        secrets: vec![insert("api-key", SecretPlace::Marker("$K"))],
    };
    assert_eq!(call(&mut plugin, &binary), HostResponse::Done);
    let signed = HostRequest::Send {
        id: 0,
        message: SocketMessage::Text("$SIG"),
        secrets: vec![sign(JEFE_MESSAGE, SecretPlace::Marker("$SIG"))],
    };
    assert_eq!(
        call(&mut plugin, &signed),
        refused(
            ErrorKind::Denied,
            "the user set the secret \"api-secret\" for other hosts than stream.example.com"
        ),
        "the signing key is for the API's host alone"
    );
    assert_eq!(
        backend.borrow_mut().sockets()[0].sent,
        [
            SentMessage::Text(String::from(r#"{"op":"auth","key":"tok-123"}"#)),
            SentMessage::Binary(b"[tok-123]".to_vec()),
        ]
    );
}

#[test]
fn the_read_licence_is_checked_before_the_secrets() {
    let backend = canned();
    let (mut plugin, link) = plugin(&backend);
    link.read_licence().set(Some(Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    }));
    let request = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/v1",
        headers: Vec::new(),
        body: &[],
        secrets: vec![insert("not-granted", SecretPlace::Header("x-k"))],
    };
    assert_eq!(
        call(&mut plugin, &request),
        refused(
            ErrorKind::Denied,
            "the node has read rows whose licence forbids sending them outside the app"
        )
    );
}

#[test]
fn services_without_secrets_fail_a_use() {
    let backend = canned();
    let net: Rc<RefCell<dyn NetBackend>> = Rc::<RefCell<CannedNet>>::clone(&backend);
    let services = HostServices::new(Logs::new(), grants()).with_net(PLUGIN, net);
    let (mut plugin, _link) = plugin_with(services);
    let request = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/v1",
        headers: Vec::new(),
        body: &[],
        secrets: vec![insert("api-key", SecretPlace::Header("x-api-key"))],
    };
    assert_eq!(
        call(&mut plugin, &request),
        refused(ErrorKind::Failed, "the app keeps no secrets for plugins")
    );
    let shown = alloc::format!(
        "{:?}",
        HostServices::new(Logs::new(), grants()).with_secrets(secrets())
    );
    assert!(!shown.contains("tok-123"), "{shown}");
    assert!(shown.contains("secrets: Some(Secrets)"), "{shown}");
}

#[test]
fn a_failure_doesnt_show_the_secrets_in_its_call() {
    let backend = canned();
    let (mut plugin, link) = plugin(&backend);
    let request = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/v1",
        headers: Vec::new(),
        body: &[],
        secrets: vec![
            insert("api-key", SecretPlace::Query("apikey")),
            sign(JEFE_MESSAGE, SecretPlace::Header("x-sign")),
        ],
    };
    // No response is set, so the canned backend fails the call quoting its URL.
    assert_eq!(call(&mut plugin, &request), HostResponse::Pending { id: 0 });
    let [result] = link.take_results().try_into().unwrap();
    let error = result.outcome.unwrap_err();
    assert_eq!(
        error.message,
        "no response is set for https://api.example.com/v1?apikey=<secret>"
    );
}

#[test]
fn a_connection_that_fails_after_a_send_hides_what_was_sent() {
    let backend = canned();
    let (mut plugin, link) = plugin(&backend);
    open_socket(&mut plugin, &link, &backend, "wss://stream.example.com/ws");
    let login = HostRequest::Send {
        id: 0,
        message: SocketMessage::Text("login $KEY"),
        secrets: vec![insert("api-key", SecretPlace::Marker("$KEY"))],
    };
    assert_eq!(call(&mut plugin, &login), HostResponse::Done);
    let events = backend.borrow_mut().sockets()[0].events.take().unwrap();
    events.fail(achart_abi::HostError {
        kind: ErrorKind::Failed,
        message: "the server refused login tok-123".into(),
    });
    let [result] = link.take_results().try_into().unwrap();
    assert_eq!(
        result.outcome.unwrap_err().message,
        "the server refused login <secret>"
    );
}

#[test]
fn a_call_the_backend_never_got_hides_nothing_in_the_next() {
    let backend = canned();
    let (mut plugin, link) = plugin(&backend);
    let with_secret = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/v1",
        headers: Vec::new(),
        body: &[],
        secrets: vec![insert("api-key", SecretPlace::Header("x-api-key"))],
    };
    {
        let _busy = backend.borrow_mut();
        assert_eq!(
            call(&mut plugin, &with_secret),
            refused(ErrorKind::Failed, "the app is using the network backend")
        );
    }
    // The next call takes the refused call's id, and quotes the token in its own URL.
    let plain = HostRequest::Http {
        method: HttpMethod::Get,
        url: "https://api.example.com/v1?q=tok-123",
        headers: Vec::new(),
        body: &[],
        secrets: Vec::new(),
    };
    assert_eq!(call(&mut plugin, &plain), HostResponse::Pending { id: 0 });
    let [result] = link.take_results().try_into().unwrap();
    assert_eq!(
        result.outcome.unwrap_err().message,
        "no response is set for https://api.example.com/v1?q=tok-123"
    );
}
