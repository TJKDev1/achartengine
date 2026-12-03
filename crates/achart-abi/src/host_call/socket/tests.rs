use alloc::string::String;
use alloc::vec;

use super::SocketEvent;
use crate::{CallValue, DecodeError};

fn events() -> [SocketEvent; 7] {
    [
        SocketEvent::Opened {
            protocol: String::from("v2"),
        },
        SocketEvent::Opened {
            protocol: String::new(),
        },
        SocketEvent::Text(String::from("{\"price\":1}")),
        SocketEvent::Text(String::new()),
        SocketEvent::Binary(vec![0, 255]),
        SocketEvent::Closed {
            code: 1000,
            reason: String::from("bye"),
        },
        SocketEvent::Closed {
            code: u16::MAX,
            reason: String::new(),
        },
    ]
}

#[test]
fn events_round_trip() {
    for event in events() {
        let bytes = event.encode().unwrap();
        assert_eq!(SocketEvent::decode(&bytes), Ok(event.clone()), "{event:?}");
    }
}

#[test]
fn the_layout_is_fixed() {
    for (event, bytes) in [
        (
            SocketEvent::Opened {
                protocol: String::from("p"),
            },
            &[0x92, 0, 0xa1, b'p'][..],
        ),
        (SocketEvent::Text(String::from("t")), &[0x92, 1, 0xa1, b't']),
        (SocketEvent::Binary(vec![7]), &[0x92, 2, 0xc4, 1, 7]),
        (
            SocketEvent::Closed {
                code: 1000,
                reason: String::from("r"),
            },
            &[0x93, 3, 0xcd, 0x03, 0xe8, 0xa1, b'r'],
        ),
    ] {
        assert_eq!(event.encode().unwrap(), bytes, "{event:?}");
    }
}

#[test]
fn only_closed_ends_the_stream() {
    let ends = events().map(|event| event.ends_stream());
    assert_eq!(ends, [false, false, false, false, false, true, true]);
}

#[test]
fn only_messages_count_bytes() {
    let bytes = events().map(|event| event.message_bytes());
    assert_eq!(bytes, [0, 0, 11, 0, 2, 0, 0], "opened and closed count 0");
}

#[test]
fn a_malformed_event_is_refused() {
    const EVENT: &str = "a socket event: tag 0 to 3, with its fields";
    for (bytes, expected, at) in [
        (&[0x91, 0][..], EVENT, 0),
        (&[0x93, 0, 0xa0, 0xa0], EVENT, 0),
        (&[0x92, 3, 0xa0], EVENT, 0),
        (&[0x92, 4, 0xa0], EVENT, 0),
        (&[0x92, 2, 0xa0], "a binary message: a bin", 2),
        (
            &[0x93, 3, 0xce, 0, 1, 0, 0, 0xa0],
            "a close code: 0 to 65535",
            2,
        ),
    ] {
        assert_eq!(
            SocketEvent::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{bytes:x?}"
        );
    }
    let trailing = [0x92, 1, 0xa0, 0];
    assert!(
        SocketEvent::decode(&trailing).is_err(),
        "a byte after the event"
    );
}
