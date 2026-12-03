use achart_abi::{
    CallResult, CallValue, ErrorKind, HostRequest, HostResponse, SocketEvent, SocketMessage,
};
use achart_core::{Licence, LicenceRule};
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::net_tests::{PLUGIN, call, canned, net_grants, plugin_sending_to, plugin_with, refused};
use super::{HostServices, Logs};
use crate::{CannedNet, MAX_SOCKETS_PER_NODE, NodeLink, SentMessage};

const URL: &str = "wss://stream.example.com/trades";

fn connect(url: &str) -> HostRequest<'_> {
    HostRequest::Connect {
        url,
        protocols: vec!["v1"],
        secrets: Vec::new(),
    }
}

fn send_text(id: u64, text: &str) -> HostRequest<'_> {
    HostRequest::Send {
        id,
        message: SocketMessage::Text(text),
        secrets: Vec::new(),
    }
}

/// Reports that connection `n` of `backend` opened with subprotocol `v1`.
fn report_opened(backend: &Rc<RefCell<CannedNet>>, n: usize) {
    let mut backend = backend.borrow_mut();
    let events = backend.sockets()[n].events.as_mut().unwrap();
    events.opened("v1").unwrap();
}

/// Reports that connection `n` of `backend` opened, and has the node take the Opened event,
/// as its next update does, so the plugin may send.
fn open(backend: &Rc<RefCell<CannedNet>>, link: &NodeLink, n: usize) {
    report_opened(backend, n);
    link.take_results();
}

#[test]
fn a_connect_answers_pending_and_its_events_reach_the_node() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    assert_eq!(
        call(&mut plugin, &connect(URL)),
        HostResponse::Pending { id: 0 }
    );
    {
        let mut backend = backend.borrow_mut();
        let [socket] = backend.sockets() else {
            panic!("one connection");
        };
        assert_eq!(socket.plugin, PLUGIN, "the backend gets the plugin's id");
        assert_eq!(socket.request.url.to_string(), URL);
        assert_eq!(socket.request.protocols, ["v1"]);
        let events = socket.events.as_mut().unwrap();
        events.opened("v1").unwrap();
        events.message(SocketMessage::Text("trade")).unwrap();
    }
    assert!(link.has_results(), "so the app wakes the node");
    let opened = SocketEvent::Opened {
        protocol: String::from("v1"),
    };
    assert_eq!(
        link.take_results(),
        [
            CallResult {
                id: 0,
                outcome: Ok(opened.encode().unwrap()),
            },
            CallResult {
                id: 0,
                outcome: Ok(SocketEvent::Text(String::from("trade")).encode().unwrap()),
            },
        ]
    );
}

#[test]
fn a_connect_is_checked_like_a_request() {
    let backend = canned();
    let (mut plugin, _link) = plugin_sending_to(&["stream.example.com"], &backend);
    assert_eq!(
        call(&mut plugin, &connect("wss://other.example.com/")),
        refused(
            ErrorKind::Denied,
            "the plugin wasn't granted the net permission for other.example.com"
        )
    );
    let twice = HostRequest::Connect {
        url: URL,
        protocols: vec!["v1", "v1"],
        secrets: Vec::new(),
    };
    assert_eq!(
        call(&mut plugin, &twice),
        refused(
            ErrorKind::Malformed,
            r#"the subprotocol "v1" is offered twice"#
        )
    );
    assert!(backend.borrow_mut().sockets().is_empty(), "none reached it");
}

#[test]
fn a_connect_and_a_send_need_a_licence_that_allows_redistribution() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    assert_eq!(
        call(&mut plugin, &connect(URL)),
        HostResponse::Pending { id: 0 }
    );
    open(&backend, &link, 0);
    let forbidden = refused(
        ErrorKind::Denied,
        "the node has read rows whose licence forbids sending them outside the app",
    );
    link.read_licence().set(Some(Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    }));
    assert_eq!(call(&mut plugin, &connect(URL)), forbidden);
    assert_eq!(call(&mut plugin, &send_text(0, "rows")), forbidden);
    link.read_licence().set(None);
    assert_eq!(
        call(&mut plugin, &send_text(0, "rows")),
        refused(
            ErrorKind::Denied,
            "the host can't tell what the node has read outside Init and Update"
        )
    );
    let mut backend = backend.borrow_mut();
    assert_eq!(backend.sockets().len(), 1, "only the first connect");
    assert!(backend.sockets()[0].sent.is_empty(), "and nothing sent");
}

#[test]
fn a_send_reaches_the_backend_once_the_connection_opened() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &connect(URL));
    let early = refused(ErrorKind::Malformed, "connection 0 hasn't opened yet");
    assert_eq!(call(&mut plugin, &send_text(0, "early")), early);
    link.take_results();
    assert_eq!(
        call(&mut plugin, &send_text(0, "early")),
        early,
        "an update before Opened doesn't open it"
    );
    report_opened(&backend, 0);
    assert_eq!(
        call(&mut plugin, &send_text(0, "early")),
        refused(ErrorKind::Malformed, "connection 0 hasn't opened yet"),
        "the node hasn't taken Opened, so the plugin can't know"
    );
    link.take_results();
    assert_eq!(
        call(&mut plugin, &send_text(0, "subscribe")),
        HostResponse::Done
    );
    let binary = HostRequest::Send {
        id: 0,
        message: SocketMessage::Binary(&[1, 2]),
        secrets: Vec::new(),
    };
    assert_eq!(call(&mut plugin, &binary), HostResponse::Done);
    assert_eq!(
        backend.borrow_mut().sockets()[0].sent,
        [
            SentMessage::Text(String::from("subscribe")),
            SentMessage::Binary(vec![1, 2]),
        ]
    );
}

#[test]
fn a_send_on_no_connection_or_an_ended_one_is_refused() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    let none = refused(ErrorKind::Malformed, "no connection 0 is open");
    assert_eq!(call(&mut plugin, &send_text(0, "a")), none);
    call(&mut plugin, &connect(URL));
    open(&backend, &link, 0);
    let events = backend.borrow_mut().sockets()[0].events.take().unwrap();
    events.closed(1000, "");
    assert_eq!(
        call(&mut plugin, &send_text(0, "a")),
        refused(ErrorKind::Failed, "connection 0 has ended")
    );
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done,
        "closing it after it ended"
    );
    assert_eq!(call(&mut plugin, &send_text(0, "a")), none);
    assert!(
        !backend.borrow_mut().sockets()[0].closed,
        "the host doesn't close a socket whose stream ended"
    );
}

#[test]
fn forgetting_a_connect_closes_it_and_drops_its_events() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &connect(URL));
    report_opened(&backend, 0);
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    assert!(!link.has_results(), "Opened is thrown away");
    assert!(backend.borrow_mut().sockets()[0].closed);
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        refused(
            ErrorKind::Malformed,
            "no host call 0 is waiting for its result"
        ),
        "a second forget"
    );
}

#[test]
fn dropping_the_services_closes_their_open_connections() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    for _ in 0..3 {
        call(&mut plugin, &connect(URL));
    }
    open(&backend, &link, 0);
    let events = backend.borrow_mut().sockets()[2].events.take().unwrap();
    events.fail(achart_abi::HostError {
        kind: ErrorKind::Failed,
        message: "refused".into(),
    });
    drop(plugin);
    let closed = backend
        .borrow_mut()
        .sockets()
        .iter()
        .map(|socket| socket.closed)
        .collect::<Vec<_>>();
    assert_eq!(closed, [true, true, false], "the failed one had ended");
}

#[test]
fn a_connect_fails_without_a_backend_or_while_the_app_holds_it() {
    let (mut plugin, _link) = plugin_with(HostServices::new(
        Logs::new(),
        net_grants(&["stream.example.com"]),
    ));
    assert_eq!(
        call(&mut plugin, &connect(URL)),
        refused(ErrorKind::Failed, "the app gives plugins no network")
    );
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &connect(URL));
    open(&backend, &link, 0);
    let held = backend.borrow_mut();
    assert_eq!(
        call(&mut plugin, &connect(URL)),
        refused(ErrorKind::Failed, "the app is using the network backend")
    );
    assert_eq!(
        call(&mut plugin, &send_text(0, "a")),
        refused(ErrorKind::Failed, "the app is using the network backend")
    );
    drop(held);
    assert_eq!(
        call(&mut plugin, &connect(URL)),
        HostResponse::Pending { id: 1 },
        "a refused call takes no id"
    );
}

#[test]
fn closing_while_the_app_holds_the_backend_ends_the_stream() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &connect(URL));
    open(&backend, &link, 0);
    let mut held = backend.borrow_mut();
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    let events = held.sockets()[0].events.as_mut().unwrap();
    assert_eq!(
        events.message(SocketMessage::Text("late")),
        Err(crate::StreamEnded),
        "the backend learns of it when it next reports"
    );
    assert!(!held.sockets()[0].closed, "close couldn't reach it");
    drop(held);
    assert!(!link.has_results());
}

#[test]
fn a_node_holds_at_most_a_few_connections() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    for id in 0..MAX_SOCKETS_PER_NODE {
        let id = u64::try_from(id).unwrap();
        assert_eq!(
            call(&mut plugin, &connect(URL)),
            HostResponse::Pending { id }
        );
    }
    let too_many = refused(
        ErrorKind::TooLarge,
        &alloc::format!(
            "the node already holds {MAX_SOCKETS_PER_NODE} connections and event streams, the \
             most it may"
        ),
    );
    assert_eq!(call(&mut plugin, &connect(URL)), too_many);
    let events = backend.borrow_mut().sockets()[0].events.take().unwrap();
    events.closed(1000, "");
    assert_eq!(
        call(&mut plugin, &connect(URL)),
        too_many,
        "an ended connection counts until the node takes its last event"
    );
    link.take_results();
    assert!(
        matches!(
            call(&mut plugin, &connect(URL)),
            HostResponse::Pending { .. }
        ),
        "then its place is free"
    );
    assert_eq!(
        call(&mut plugin, &send_text(0, "a")),
        refused(ErrorKind::Malformed, "no connection 0 is open"),
        "and it's gone"
    );
}

#[test]
fn a_connection_whose_end_the_node_read_is_gone() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &connect(URL));
    open(&backend, &link, 0);
    let events = backend.borrow_mut().sockets()[0].events.take().unwrap();
    events.closed(1000, "");
    link.take_results();
    assert_eq!(
        call(&mut plugin, &send_text(0, "a")),
        refused(ErrorKind::Malformed, "no connection 0 is open")
    );
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        refused(
            ErrorKind::Malformed,
            "no host call 0 is waiting for its result"
        )
    );
}
