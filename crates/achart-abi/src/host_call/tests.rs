use super::{HostRequest, HostResponse, LogLevel};
use crate::DecodeError;
use alloc::vec::Vec;

fn requests() -> Vec<HostRequest<'static>> {
    LogLevel::ALL
        .into_iter()
        .map(|level| HostRequest::Log {
            level,
            message: "warming up",
        })
        .chain([HostRequest::Log {
            level: LogLevel::Info,
            message: "",
        }])
        .collect()
}

fn responses() -> [HostResponse; 4] {
    [
        HostResponse::Done,
        HostResponse::Pending { id: 0 },
        HostResponse::Pending { id: u64::MAX },
        HostResponse::Error("unknown host call".into()),
    ]
}

#[test]
fn requests_and_responses_round_trip() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        assert_eq!(HostRequest::decode(&bytes), Ok(request), "{request:?}");
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        assert_eq!(
            HostResponse::decode(&bytes),
            Ok(response.clone()),
            "{response:?}"
        );
    }
}

#[test]
fn the_layout_is_fixed() {
    let levels = LogLevel::ALL.map(|level| {
        let bytes = HostRequest::Log { level, message: "" }.encode().unwrap();
        bytes[2]
    });
    assert_eq!(levels, [0, 1, 2, 3, 4], "levels count up from error");
    let log = HostRequest::Log {
        level: LogLevel::Warn,
        message: "hi",
    };
    assert_eq!(
        log.encode().unwrap(),
        [0x93, 0, 1, 0xa2, b'h', b'i'],
        "a log line"
    );
    let answers = [
        (HostResponse::Done, &[0x91, 0][..]),
        (HostResponse::Pending { id: 9 }, &[0x92, 1, 9]),
        (
            HostResponse::Error("no".into()),
            &[0x92, 2, 0xa2, b'n', b'o'],
        ),
    ];
    for (answer, bytes) in answers {
        assert_eq!(answer.encode().unwrap(), bytes, "{answer:?}");
    }
}

#[test]
fn levels_are_ordered_by_how_much_they_matter() {
    assert!(LogLevel::Error < LogLevel::Warn, "error comes first");
    assert!(LogLevel::Debug < LogLevel::Trace, "trace comes last");
}

#[test]
fn unknown_calls_and_answers_are_refused() {
    let expected_request = "a host call: tag 0, with its fields";
    for bytes in [
        &[0x93, 1, 0, 0xa0][..], // tag 1
        &[0x92, 0, 0],           // a log of 2 fields
        &[0x94, 0, 0, 0xa0, 0],  // a log of 4 fields
    ] {
        assert!(
            matches!(
                HostRequest::decode(bytes),
                Err(DecodeError::Malformed { expected, at: 0 }) if expected == expected_request
            ),
            "{bytes:x?}"
        );
    }
    let expected_response = "a host call's answer: tag 0 to 2, with its fields";
    for bytes in [
        &[0x91, 3][..], // tag 3
        &[0x92, 0, 0],  // done with a field
        &[0x91, 1],     // pending without an id
        &[0x91, 2],     // an error without a message
    ] {
        assert!(
            matches!(
                HostResponse::decode(bytes),
                Err(DecodeError::Malformed { expected, at: 0 }) if expected == expected_response
            ),
            "{bytes:x?}"
        );
    }
}

#[test]
fn an_unknown_level_is_refused_where_it_is() {
    assert_eq!(
        HostRequest::decode(&[0x93, 0, 5, 0xa0]),
        Err(DecodeError::Malformed {
            expected: "a log level: 0 to 4",
            at: 2,
        })
    );
}

#[test]
fn bytes_after_a_call_or_an_answer_are_refused() {
    assert_eq!(
        HostRequest::decode(&[0x93, 0, 0, 0xa0, 0]),
        Err(DecodeError::TrailingBytes { at: 4 }),
        "a log line"
    );
    assert_eq!(
        HostResponse::decode(&[0x91, 0, 0]),
        Err(DecodeError::TrailingBytes { at: 2 }),
        "done"
    );
}

#[test]
fn every_truncated_call_or_answer_is_an_error() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                HostRequest::decode(&bytes[..len]).is_err(),
                "{request:?}, {len} bytes"
            );
        }
    }
    for response in responses() {
        let bytes = response.encode().unwrap();
        for len in 0..bytes.len() {
            assert!(
                HostResponse::decode(&bytes[..len]).is_err(),
                "{response:?}, {len} bytes"
            );
        }
    }
}
