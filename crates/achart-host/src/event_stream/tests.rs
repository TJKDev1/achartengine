use achart_abi::manifest::{Manifest, Permission, Role};
use achart_abi::{CallResult, CallValue, ErrorKind, HostError, HttpMethod, SocketEvent};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::{EventParser, ServerEvents, check_event_stream};
use crate::link::StreamState;
use crate::{Grants, MAX_UNREAD_SOCKET_BYTES, NodeLink, StreamEnded};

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

fn event(event: &str, data: &str, id: &str) -> SocketEvent {
    SocketEvent::ServerEvent {
        event: event.into(),
        data: data.into(),
        id: id.into(),
    }
}

/// The events `chunks` end, fed to one parser in order.
fn parse(chunks: &[&[u8]]) -> Vec<SocketEvent> {
    let mut parser = EventParser::default();
    chunks.iter().flat_map(|chunk| parser.feed(chunk)).collect()
}

fn result(event: &SocketEvent) -> CallResult {
    CallResult {
        id: 0,
        outcome: Ok(event.encode().unwrap()),
    }
}

fn failed(kind: ErrorKind, message: &str) -> CallResult {
    CallResult {
        id: 0,
        outcome: Err(error(kind, message)),
    }
}

/// The events of event stream call 0, and the link they reach.
fn server_events() -> (ServerEvents, NodeLink) {
    let grants = grants(&["stream.example.com"]);
    let request = check_event_stream((&grants).into(), "https://stream.example.com/", &[]).unwrap();
    let link = NodeLink::default();
    let events = ServerEvents::new(0, link.inbox().clone(), &request);
    (events, link)
}

fn opened() -> SocketEvent {
    SocketEvent::Opened {
        protocol: String::new(),
    }
}

#[test]
fn an_event_stream_is_checked_as_a_get() {
    let grants = grants(&["stream.example.com"]);
    let url = "https://stream.example.com/events";
    let request = check_event_stream((&grants).into(), url, &[("Last-Event-ID", "41")]).unwrap();
    assert_eq!(request.method, HttpMethod::Get);
    assert_eq!(request.url.to_string(), url);
    assert_eq!(
        request.headers,
        [(String::from("Last-Event-ID"), String::from("41"))]
    );
    assert!(request.body.is_empty());
    for (url, headers, refusal) in [
        (
            "https://other.example.com/",
            &[][..],
            error(
                ErrorKind::Denied,
                "the plugin wasn't granted the net permission for other.example.com",
            ),
        ),
        (
            "wss://stream.example.com/",
            &[],
            error(
                ErrorKind::Malformed,
                "a URL must start with https:// or http://",
            ),
        ),
        (
            url,
            &[("host", "other.example.com")],
            error(ErrorKind::Malformed, "the host sets the host header itself"),
        ),
        (
            url,
            &[("Accept", "application/json")],
            error(
                ErrorKind::Malformed,
                "the host sets an event stream's accept header itself",
            ),
        ),
    ] {
        assert_eq!(
            check_event_stream((&grants).into(), url, headers),
            Err(refusal),
            "{url} {headers:?}"
        );
    }
}

#[test]
fn a_blank_line_ends_an_event() {
    assert_eq!(
        parse(&[b"data: a\n\ndata:b\n\n"]),
        [event("message", "a", ""), event("message", "b", "")],
        "one space after the colon is dropped"
    );
    assert_eq!(
        parse(&[b"data:  two spaces\n\n"]),
        [event("message", " two spaces", "")],
        "only one"
    );
    assert_eq!(parse(&[b"data: a\n"]), [], "an event that hasn't ended");
}

#[test]
fn data_lines_join_with_line_feeds() {
    assert_eq!(
        parse(&[b"data: a\ndata\ndata: b\n\n"]),
        [event("message", "a\n\nb", "")],
        "a field with no colon has an empty value"
    );
    assert_eq!(
        parse(&[b"data:\n\n"]),
        [event("message", "", "")],
        "an empty data line is data"
    );
}

#[test]
fn an_event_without_data_is_dropped_with_its_type() {
    assert_eq!(
        parse(&[b"event: ping\n\n\ndata: a\n\n"]),
        [event("message", "a", "")]
    );
}

#[test]
fn the_type_lasts_one_event_and_the_id_lasts_until_set_again() {
    assert_eq!(
        parse(&[b"event: trade\nid: 7\ndata: a\n\ndata: b\n\nid\ndata: c\n\n"]),
        [
            event("trade", "a", "7"),
            event("message", "b", "7"),
            event("message", "c", ""),
        ]
    );
    assert_eq!(
        parse(&[b"id: 7\n\nevent:\ndata: a\n\n"]),
        [event("message", "a", "7")],
        "an id set by an event with no data, and an empty type"
    );
    assert_eq!(
        parse(&[b"id: 7\nid: 8\0\ndata: a\n\n"]),
        [event("message", "a", "7")],
        "an id holding NUL is ignored"
    );
}

#[test]
fn comments_retry_and_unknown_fields_are_ignored() {
    assert_eq!(
        parse(&[b": keep-alive\nretry: 3000\nfoo: bar\nData: x\ndata: a\n\n"]),
        [event("message", "a", "")],
        "field names are case-sensitive"
    );
}

#[test]
fn lines_end_in_cr_lf_or_crlf_even_across_pieces() {
    let expected = [event("message", "a", ""), event("message", "b", "")];
    for chunks in [
        &[&b"data: a\r\rdata: b\r\n\r\n"[..]][..],
        &[b"data: a\r", b"\n\r\ndata: b\n\r", b"\n"],
        &[b"data: a\r", b"\r", b"data: b\n", b"\n"],
        &[b"da", b"ta: a\n", b"\nd", b"ata: b\n\n"],
    ] {
        assert_eq!(parse(chunks), expected, "{chunks:?}");
    }
    assert_eq!(
        parse(&[b"data: a\r", b"\n", b"\n"]),
        [event("message", "a", "")],
        "the LF after a CR in the last piece belongs to its line"
    );
    assert_eq!(
        parse(&[b"data: a\r", b"", b"\ndata: b\n\n"]),
        [event("message", "a\nb", "")],
        "even with empty bytes between them, so the LF ends no event"
    );
}

#[test]
fn a_byte_order_mark_is_dropped_only_at_the_start() {
    assert_eq!(
        parse(&[b"\xef\xbb", b"\xbfdata: a\n\n\xef\xbb\xbfdata: b\n\n"]),
        [event("message", "a", "")],
        "a second one is part of the field's name"
    );
}

#[test]
fn bytes_that_arent_utf8_become_replacement_characters() {
    assert_eq!(
        parse(&[b"data: \xe2\x82", b"\xac \xff\n\n"]),
        [event("message", "\u{20ac} \u{fffd}", "")],
        "a character split across pieces stays whole"
    );
}

#[test]
fn an_unfinished_event_counts_its_bytes() {
    let mut parser = EventParser::default();
    parser.feed(b"id: 12\nevent: e\ndata: ab\nda");
    assert_eq!(
        parser.unfinished_bytes(),
        2 + 1 + 3 + 2,
        "the id, type, data and line"
    );
    parser.feed(b"ta: c\n\n");
    assert_eq!(parser.unfinished_bytes(), 2, "the id lasts");
}

#[test]
fn the_stream_resumes_from_the_requests_last_event_id() {
    let grants = grants(&["stream.example.com"]);
    let url = "https://stream.example.com/events";
    let request = check_event_stream((&grants).into(), url, &[("Last-Event-ID", "41")]).unwrap();
    let link = NodeLink::default();
    let mut events = ServerEvents::new(0, link.inbox().clone(), &request);
    events.response(200, "text/event-stream").unwrap();
    events.body(b"data: a\n\nid: 42\ndata: b\n\n").unwrap();
    assert_eq!(
        link.take_results(),
        [
            result(&opened()),
            result(&event("message", "a", "41")),
            result(&event("message", "b", "42")),
        ]
    );
}

#[test]
fn a_response_opens_the_stream_and_its_events_reach_the_node() {
    let (mut events, link) = server_events();
    events
        .response(200, "Text/Event-Stream; charset=utf-8")
        .unwrap();
    events.body(b"id: 1\ndata: a\n\nda").unwrap();
    assert_eq!(link.inbox().stream_state(0), StreamState::Opening);
    assert_eq!(
        link.take_results(),
        [result(&opened()), result(&event("message", "a", "1"))]
    );
    events.body(b"ta: b\n").unwrap();
    events.ended();
    assert_eq!(
        link.take_results(),
        [result(&SocketEvent::Closed {
            code: 1000,
            reason: String::new(),
        })],
        "the unfinished event is dropped"
    );
    assert!(!link.inbox().knows_stream(0));
}

#[test]
fn a_response_that_isnt_an_event_stream_fails_it() {
    for (status, content_type, message) in [
        (
            401,
            "text/event-stream",
            "the server answered with status 401",
        ),
        (
            301,
            "text/event-stream",
            "the server answered with status 301",
        ),
        (
            200,
            "application/json",
            r#"the server sent "application/json", not text/event-stream"#,
        ),
        (200, "", r#"the server sent "", not text/event-stream"#),
        (
            200,
            "text/event-streams",
            r#"the server sent "text/event-streams", not text/event-stream"#,
        ),
    ] {
        let (mut events, link) = server_events();
        assert_eq!(
            events.response(status, content_type),
            Err(StreamEnded),
            "{status} {content_type}"
        );
        assert_eq!(
            events.body(b"data: a\n\n"),
            Err(StreamEnded),
            "the backend should close it"
        );
        assert_eq!(
            link.take_results(),
            [failed(ErrorKind::Failed, message)],
            "{status} {content_type}"
        );
    }
}

#[test]
fn the_body_must_follow_one_response() {
    let (mut events, link) = server_events();
    assert_eq!(events.body(b""), Err(StreamEnded));
    assert_eq!(
        link.take_results(),
        [failed(
            ErrorKind::Failed,
            "the app reported the body before the response"
        )]
    );
    let (mut events, link) = server_events();
    events.response(200, "text/event-stream").unwrap();
    assert_eq!(events.response(200, "text/event-stream"), Err(StreamEnded));
    assert_eq!(
        link.take_results(),
        [
            result(&opened()),
            failed(ErrorKind::Failed, "the app reported the response twice"),
        ]
    );
}

#[test]
fn an_event_that_never_ends_fails_the_stream() {
    let (mut events, link) = server_events();
    events.response(200, "text/event-stream").unwrap();
    let filler = vec![b'a'; MAX_UNREAD_SOCKET_BYTES];
    events.body(b"data: ").unwrap();
    events
        .body(&filler[..MAX_UNREAD_SOCKET_BYTES - 6])
        .expect("at the limit");
    assert_eq!(events.body(b"a"), Err(StreamEnded), "past it");
    assert_eq!(
        link.take_results(),
        [
            result(&opened()),
            failed(
                ErrorKind::TooLarge,
                &alloc::format!(
                    "the server sent more than {MAX_UNREAD_SOCKET_BYTES} bytes without ending an \
                     event"
                ),
            ),
        ]
    );
}

#[test]
fn a_failure_or_a_drop_ends_the_stream() {
    let (events, link) = server_events();
    events.fail(error(ErrorKind::Failed, "TLS failed"));
    assert_eq!(
        link.take_results(),
        [failed(ErrorKind::Failed, "TLS failed")]
    );
    let (mut events, link) = server_events();
    events.response(200, "text/event-stream").unwrap();
    drop(events);
    assert_eq!(
        link.take_results(),
        [
            result(&opened()),
            failed(
                ErrorKind::Failed,
                "the app dropped the connection without ending it"
            ),
        ]
    );
}

#[test]
fn an_end_before_the_response_fails_the_stream() {
    let (events, link) = server_events();
    events.ended();
    assert_eq!(
        link.take_results(),
        [failed(
            ErrorKind::Failed,
            "the response ended before the app reported it"
        )],
        "not a clean Closed on a stream that never opened"
    );
}
