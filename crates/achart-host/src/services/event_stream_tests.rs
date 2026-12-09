use achart_abi::{
    CallResult, CallValue, ErrorKind, HostRequest, HostResponse, HttpMethod, SocketEvent,
    SocketMessage,
};
use achart_core::{Licence, LicenceRule};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::net_tests::{PLUGIN, call, canned, plugin_sending_to, refused};
use crate::MAX_SOCKETS_PER_NODE;

const URL: &str = "https://stream.example.com/events";

fn event_stream(url: &str) -> HostRequest<'_> {
    HostRequest::EventStream {
        url,
        headers: vec![("authorization", "Bearer t")],
        secrets: Vec::new(),
    }
}

#[test]
fn an_event_stream_answers_pending_and_its_events_reach_the_node() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    assert_eq!(
        call(&mut plugin, &event_stream(URL)),
        HostResponse::Pending { id: 0 }
    );
    {
        let mut backend = backend.borrow_mut();
        let [stream] = backend.event_streams() else {
            panic!("one event stream");
        };
        assert_eq!(stream.plugin, PLUGIN, "the backend gets the plugin's id");
        assert_eq!(stream.request.method, HttpMethod::Get);
        assert_eq!(stream.request.url.to_string(), URL);
        assert_eq!(
            stream.request.headers,
            [(String::from("authorization"), String::from("Bearer t"))]
        );
        let events = stream.events.as_mut().unwrap();
        events.response(200, "text/event-stream").unwrap();
        events.body(b"event: trade\ndata: 1\n\n").unwrap();
    }
    assert!(link.has_results(), "so the app wakes the node");
    let opened = SocketEvent::Opened {
        protocol: String::new(),
    };
    let trade = SocketEvent::ServerEvent {
        event: String::from("trade"),
        data: String::from("1"),
        id: String::new(),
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
                outcome: Ok(trade.encode().unwrap()),
            },
        ]
    );
}

#[test]
fn the_services_refuse_an_event_stream_as_they_refuse_a_get() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    assert_eq!(
        call(&mut plugin, &event_stream("https://other.example.com/")),
        refused(
            ErrorKind::Denied,
            "the plugin wasn't granted the net permission for other.example.com"
        )
    );
    let accept = HostRequest::EventStream {
        url: URL,
        headers: vec![("accept", "*/*")],
        secrets: Vec::new(),
    };
    assert_eq!(
        call(&mut plugin, &accept),
        refused(
            ErrorKind::Malformed,
            "the host sets an event stream's accept header itself"
        )
    );
    link.read_licence().set(Some(Licence {
        export: LicenceRule::Allowed,
        redistribute: LicenceRule::Forbidden,
    }));
    assert_eq!(
        call(&mut plugin, &event_stream(URL)),
        refused(
            ErrorKind::Denied,
            "the node has read rows whose licence forbids sending them outside the app"
        )
    );
    assert!(
        backend.borrow_mut().event_streams().is_empty(),
        "none reached it"
    );
}

#[test]
fn an_event_stream_takes_no_sends() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &event_stream(URL));
    backend.borrow_mut().event_streams()[0]
        .events
        .as_mut()
        .unwrap()
        .response(200, "text/event-stream")
        .unwrap();
    link.take_results();
    let send = HostRequest::Send {
        id: 0,
        message: SocketMessage::Text("a"),
        secrets: Vec::new(),
    };
    assert_eq!(
        call(&mut plugin, &send),
        refused(
            ErrorKind::Malformed,
            "0 is an event stream, which takes no messages"
        )
    );
}

#[test]
fn forgetting_or_dropping_closes_an_event_stream() {
    let backend = canned();
    let (mut plugin, link) = plugin_sending_to(&["stream.example.com"], &backend);
    call(&mut plugin, &event_stream(URL));
    call(&mut plugin, &event_stream(URL));
    assert_eq!(
        call(&mut plugin, &HostRequest::Forget { id: 0 }),
        HostResponse::Done
    );
    assert!(!link.has_results());
    assert!(backend.borrow_mut().event_streams()[0].closed);
    assert!(!backend.borrow_mut().event_streams()[1].closed);
    drop(plugin);
    assert!(backend.borrow_mut().event_streams()[1].closed);
}

#[test]
fn connections_and_event_streams_share_the_limit_and_the_numbers() {
    let backend = canned();
    let (mut plugin, _link) = plugin_sending_to(&["stream.example.com"], &backend);
    let connect = HostRequest::Connect {
        url: "wss://stream.example.com/trades",
        protocols: vec![],
        secrets: Vec::new(),
    };
    for n in 0..MAX_SOCKETS_PER_NODE {
        let request = if n % 2 == 0 {
            &connect
        } else {
            &event_stream(URL)
        };
        assert!(matches!(
            call(&mut plugin, request),
            HostResponse::Pending { .. }
        ));
    }
    let too_many = refused(
        ErrorKind::TooLarge,
        &alloc::format!(
            "the node already holds {MAX_SOCKETS_PER_NODE} connections and event streams, the \
             most it may"
        ),
    );
    assert_eq!(call(&mut plugin, &event_stream(URL)), too_many);
    assert_eq!(call(&mut plugin, &connect), too_many);
    let mut backend = backend.borrow_mut();
    let socket_ids: Vec<u64> = backend.sockets().iter().map(|s| s.id.0).collect();
    let stream_ids: Vec<u64> = backend.event_streams().iter().map(|s| s.id.0).collect();
    assert_eq!(socket_ids, [0, 2, 4, 6]);
    assert_eq!(stream_ids, [1, 3, 5, 7]);
}
