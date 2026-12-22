use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{CallResult, CallValue, ErrorKind, HostError, SocketEvent, SocketMessage};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{
    MAX_UNREAD_SOCKET_BYTES, MAX_UNREAD_SOCKET_EVENTS, SocketEvents, StreamEnded, check_connect,
};
use crate::link::StreamState;
use crate::{Grants, NodeLink};

fn grants(hosts: &[&str]) -> Grants {
    let net = Permission::Net(hosts.iter().map(ToString::to_string).collect());
    let manifest = Manifest {
        id: "test.feed".into(),
        version: "1.0.0".into(),
        roles: vec![Role::Compute],
        permissions: vec![net.clone()],
        name: None,
        icon: None,
    };
    Grants::new(&manifest, &[net])
}

fn error(kind: ErrorKind, message: &str) -> HostError {
    HostError {
        kind,
        message: message.into(),
    }
}

/// The events of connect call 0, which offered `v1`, and the link they reach.
fn events() -> (SocketEvents, NodeLink) {
    let link = NodeLink::default();
    let events = SocketEvents::new(0, link.inbox().clone(), vec![String::from("v1")]);
    (events, link)
}

fn result(event: &SocketEvent) -> CallResult {
    CallResult {
        id: 0,
        outcome: Ok(event.encode().unwrap()),
    }
}

fn opened() -> SocketEvent {
    SocketEvent::Opened {
        protocol: String::from("v1"),
    }
}

#[test]
fn a_connect_needs_net_for_its_host_and_a_secure_scheme_off_localhost() {
    let grants = grants(&["stream.example.com", "localhost:9000"]);
    for url in [
        "wss://stream.example.com/trades",
        "wss://STREAM.example.com/",
        "ws://localhost:9000/",
    ] {
        assert!(check_connect((&grants).into(), url, &[]).is_ok(), "{url}");
    }
    for (url, refusal) in [
        (
            "wss://other.example.com/",
            error(
                ErrorKind::Denied,
                "the plugin wasn't granted the net permission for other.example.com",
            ),
        ),
        (
            "ws://stream.example.com/",
            error(
                ErrorKind::Denied,
                "plain ws may only reach localhost, not stream.example.com; use wss",
            ),
        ),
        (
            "https://stream.example.com/",
            error(
                ErrorKind::Malformed,
                "a URL must start with wss:// or ws://",
            ),
        ),
    ] {
        assert_eq!(
            check_connect((&grants).into(), url, &[]),
            Err(refusal),
            "{url}"
        );
    }
}

#[test]
fn subprotocols_must_be_tokens_offered_once() {
    let grants = grants(&["stream.example.com"]);
    let url = "wss://stream.example.com/";
    let request = check_connect((&grants).into(), url, &["v2.json", "v1"]).unwrap();
    assert_eq!(request.url.to_string(), url);
    assert_eq!(
        request.protocols,
        ["v2.json", "v1"],
        "in the plugin's order"
    );
    for (protocols, message) in [
        (
            &["v1", "v1"][..],
            r#"the subprotocol "v1" is offered twice"#,
        ),
        (
            &[""],
            r#""" isn't a subprotocol: letters, digits and !#$%&'*+-.^_`|~"#,
        ),
        (
            &["v1, v2"],
            r#""v1, v2" isn't a subprotocol: letters, digits and !#$%&'*+-.^_`|~"#,
        ),
    ] {
        assert_eq!(
            check_connect((&grants).into(), url, protocols),
            Err(error(ErrorKind::Malformed, message)),
            "{protocols:?}"
        );
    }
}

#[test]
fn events_reach_the_node_in_order_until_the_stream_closes() {
    let (mut events, link) = events();
    let inbox = link.inbox();
    assert_eq!(inbox.stream_state(0), StreamState::Opening);
    events.opened("v1").unwrap();
    events.message(SocketMessage::Text("a")).unwrap();
    assert_eq!(
        inbox.stream_state(0),
        StreamState::Opening,
        "the node hasn't taken Opened yet"
    );
    assert!(link.has_results());
    assert_eq!(
        link.take_results(),
        [
            result(&opened()),
            result(&SocketEvent::Text(String::from("a"))),
        ]
    );
    assert_eq!(inbox.stream_state(0), StreamState::Open);
    events.message(SocketMessage::Binary(&[1])).unwrap();
    events.closed(1001, "going away");
    assert_eq!(inbox.stream_state(0), StreamState::Ended);
    assert!(inbox.knows_stream(0), "its last events wait for the node");
    assert_eq!(
        link.take_results(),
        [
            result(&SocketEvent::Binary(vec![1])),
            result(&SocketEvent::Closed {
                code: 1001,
                reason: String::from("going away"),
            }),
        ]
    );
    assert!(!inbox.knows_stream(0), "gone once the node took them");
}

#[test]
fn a_failure_ends_the_stream() {
    let (events, link) = events();
    events.fail(error(ErrorKind::Failed, "TLS failed"));
    assert_eq!(link.inbox().stream_state(0), StreamState::Ended);
    assert_eq!(
        link.take_results(),
        [CallResult {
            id: 0,
            outcome: Err(error(ErrorKind::Failed, "TLS failed")),
        }]
    );
}

#[test]
fn a_subprotocol_the_plugin_didnt_offer_fails_the_stream() {
    let (mut unoffered, link) = events();
    assert_eq!(unoffered.opened("v2"), Err(StreamEnded));
    assert_eq!(
        link.take_results(),
        [CallResult {
            id: 0,
            outcome: Err(error(
                ErrorKind::Failed,
                r#"the server chose the subprotocol "v2", which the plugin didn't offer"#
            )),
        }]
    );
    let (mut events, link) = events();
    events.opened("").unwrap();
    assert_eq!(
        link.take_results(),
        [result(&SocketEvent::Opened {
            protocol: String::new()
        })],
        "the server may choose none"
    );
}

#[test]
fn dropping_the_events_fails_an_open_stream() {
    let (mut events, link) = events();
    events.opened("").unwrap();
    drop(events);
    let results = link.take_results();
    assert_eq!(
        results.last().map(|result| &result.outcome),
        Some(&Err(error(
            ErrorKind::Failed,
            "the app dropped the connection without ending it"
        )))
    );
    assert_eq!(link.inbox().stream_state(0), StreamState::Ended);
}

/// A backend's reports on a connection, ending with the one whose answer a test checks.
type Report = dyn Fn(&mut SocketEvents) -> Result<(), StreamEnded>;

#[test]
fn events_out_of_order_fail_the_stream() {
    let message_first = |events: &mut SocketEvents| events.message(SocketMessage::Text("a"));
    let opened_twice = |events: &mut SocketEvents| {
        events.opened("").unwrap();
        events.opened("")
    };
    let cases: [(&Report, &str); 2] = [
        (
            &message_first,
            "the app reported a message before the connection opened",
        ),
        (&opened_twice, "the app opened the connection twice"),
    ];
    for (report, message) in cases {
        let (mut events, link) = events();
        assert_eq!(report(&mut events), Err(StreamEnded), "{message}");
        let results = link.take_results();
        assert_eq!(
            results.last().map(|result| &result.outcome),
            Some(&Err(error(ErrorKind::Failed, message)))
        );
        assert_eq!(
            events.message(SocketMessage::Text("b")),
            Err(StreamEnded),
            "nothing more after the failure"
        );
        drop(events);
        assert!(!link.has_results(), "dropping it adds nothing: {message}");
    }
}

#[test]
fn a_stream_the_host_ended_tells_the_backend() {
    let (mut events, link) = events();
    events.opened("").unwrap();
    events.message(SocketMessage::Text("a")).unwrap();
    assert!(link.inbox().end_stream(0), "it was open");
    assert!(!link.has_results(), "the waiting events are thrown away");
    assert_eq!(events.message(SocketMessage::Text("b")), Err(StreamEnded));
    assert_eq!(events.opened(""), Err(StreamEnded));
    events.closed(1000, "");
    assert!(!link.has_results(), "closing an ended stream adds nothing");
    assert!(!link.inbox().end_stream(0), "it had ended");
}

/// Reports `count` text messages of `bytes` bytes each.
fn report_texts(events: &mut SocketEvents, count: usize, bytes: usize) -> Result<(), StreamEnded> {
    let text = "x".repeat(bytes);
    for _ in 0..count {
        events.message(SocketMessage::Text(&text))?;
    }
    Ok(())
}

#[test]
fn a_node_that_falls_behind_loses_the_connection() {
    let too_large = Err(error(
        ErrorKind::TooLarge,
        "the plugin fell behind: its unread messages passed the host's limit",
    ));
    let chunk = MAX_UNREAD_SOCKET_BYTES / 4;
    // Opened counts as an event, so the messages may take the rest.
    let cases = [
        (MAX_UNREAD_SOCKET_EVENTS - 1, 1, Ok(())),
        (MAX_UNREAD_SOCKET_EVENTS, 1, Err(StreamEnded)),
        (4, chunk, Ok(())),
        (5, chunk, Err(StreamEnded)),
    ];
    for (count, bytes, reported) in cases {
        let (mut events, link) = events();
        events.opened("").unwrap();
        assert_eq!(
            report_texts(&mut events, count, bytes),
            reported,
            "{count} messages of {bytes} bytes"
        );
        let results = link.take_results();
        let last = results.last().map(|result| &result.outcome);
        if reported.is_ok() {
            assert_eq!(results.len(), count + 1, "{count} of {bytes}: all arrive");
            assert_ne!(last, Some(&too_large));
        } else {
            assert_eq!(last, Some(&too_large), "{count} of {bytes}");
            assert_eq!(results.len(), count + 1, "the events before the limit stay");
        }
    }
}

#[test]
fn reading_the_events_makes_room_for_more() {
    let (mut events, link) = events();
    events.opened("").unwrap();
    link.take_results();
    for _ in 0..3 {
        report_texts(&mut events, MAX_UNREAD_SOCKET_EVENTS - 1, 0).unwrap();
        assert_eq!(link.take_results().len(), MAX_UNREAD_SOCKET_EVENTS - 1);
    }
    let text = "x".repeat(MAX_UNREAD_SOCKET_BYTES);
    events.message(SocketMessage::Text(&text)).unwrap();
    link.take_results();
    events.message(SocketMessage::Text(&text)).unwrap();
}

#[test]
fn a_nodes_connections_share_its_limits() {
    let link = NodeLink::default();
    let mut first = SocketEvents::new(0, link.inbox().clone(), Vec::new());
    let mut second = SocketEvents::new(1, link.inbox().clone(), Vec::new());
    first.opened("").unwrap();
    second.opened("").unwrap();
    let half = MAX_UNREAD_SOCKET_BYTES / 2;
    report_texts(&mut first, 1, half).unwrap();
    report_texts(&mut second, 1, half).unwrap();
    first.closed(1000, "");
    assert_eq!(
        report_texts(&mut second, 1, 1),
        Err(StreamEnded),
        "a closed stream's unread messages still count until the node takes them"
    );
    link.take_results();
    let mut third = SocketEvents::new(2, link.inbox().clone(), Vec::new());
    third.opened("").unwrap();
    report_texts(&mut third, 1, MAX_UNREAD_SOCKET_BYTES - 1).unwrap();
}

#[test]
fn closing_past_the_limit_still_closes() {
    let (mut events, link) = events();
    events.opened("").unwrap();
    report_texts(&mut events, MAX_UNREAD_SOCKET_EVENTS - 1, 0).unwrap();
    events.closed(1000, "");
    let results: Vec<CallResult> = link.take_results();
    assert_eq!(
        results.last(),
        Some(&result(&SocketEvent::Closed {
            code: 1000,
            reason: String::new(),
        }))
    );
}

#[test]
fn stream_ended_says_what_to_do() {
    assert_eq!(
        StreamEnded.to_string(),
        "the host ended the connection's stream; close the socket"
    );
}

#[test]
fn the_events_show_their_call_and_whether_they_ended() {
    let (mut events, _link) = events();
    assert_eq!(
        alloc::format!("{events:?}"),
        r#"SocketEvents { id: 0, ended: false, offered: ["v1"] }"#
    );
    assert_eq!(
        events.message(SocketMessage::Text("early")),
        Err(StreamEnded)
    );
    assert_eq!(
        alloc::format!("{events:?}"),
        r#"SocketEvents { id: 0, ended: true, offered: ["v1"] }"#
    );
}

#[test]
fn a_nodes_connections_share_its_count_of_events() {
    let link = NodeLink::default();
    let mut first = SocketEvents::new(0, link.inbox().clone(), Vec::new());
    let mut second = SocketEvents::new(1, link.inbox().clone(), Vec::new());
    first.opened("").unwrap();
    second.opened("").unwrap();
    let half = MAX_UNREAD_SOCKET_EVENTS / 2;
    report_texts(&mut first, half - 1, 0).unwrap();
    report_texts(&mut second, half - 1, 0).unwrap();
    assert_eq!(
        report_texts(&mut second, 1, 0),
        Err(StreamEnded),
        "the two Opened events and the messages fill the count"
    );
}
