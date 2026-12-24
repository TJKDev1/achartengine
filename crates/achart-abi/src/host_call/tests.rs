use super::{
    ErrorKind, HostError, HostRequest, HostResponse, HttpMethod, LogLevel, SecretPlace, SecretUse,
    SocketMessage,
};
use crate::DecodeError;
use crate::commands::Availability;
use achart_draw::text::Run;
use achart_draw::theme::{FontToken, WeightToken};
use achart_draw::{Font, Weight};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

fn requests() -> Vec<HostRequest<'static>> {
    LogLevel::ALL
        .into_iter()
        .map(|level| HostRequest::Log {
            level,
            message: "warming up",
        })
        .chain([
            HostRequest::Log {
                level: LogLevel::Info,
                message: "",
            },
            HostRequest::StorageGet { key: "cache" },
            HostRequest::StorageSet {
                key: "cache",
                value: &[1, 2, 3],
            },
            HostRequest::StorageSet {
                key: "",
                value: &[],
            },
            HostRequest::StorageDelete { key: "cache" },
            HostRequest::StorageKeys,
            HostRequest::StorageClaim { name: "paper" },
            HostRequest::Forget { id: 0 },
            HostRequest::Forget { id: u64::MAX },
            HostRequest::Http {
                method: HttpMethod::Post,
                url: "https://api.example.com/orders?limit=5",
                headers: alloc::vec![("accept", "application/json"), ("x-empty", "")],
                body: b"{}",
                secrets: alloc::vec![SecretUse::Insert {
                    secret: "api-key",
                    place: SecretPlace::Header("x-api-key"),
                }],
            },
        ])
        .chain(stream_requests())
        .chain([
            HostRequest::Publish {
                topic: "alert",
                message: &[0x92, 1, 0xa0],
            },
            HostRequest::Publish {
                topic: "",
                message: &[],
            },
            HostRequest::Subscribe { topic: "alert" },
        ])
        .chain(service_requests())
        .chain(measure_requests())
        .chain(HttpMethod::ALL.map(|method| HostRequest::Http {
            method,
            url: "",
            headers: Vec::new(),
            body: &[],
            secrets: Vec::new(),
        }))
        .collect()
}

/// The calls to services, and those that serve them.
fn service_requests() -> [HostRequest<'static>; 5] {
    [
        HostRequest::CallService {
            service: "symbols.search",
            request: &[0xa3, b'B', b'T', b'C'],
        },
        HostRequest::CallService {
            service: "",
            request: &[],
        },
        HostRequest::Serve {
            service: "symbols.search",
        },
        HostRequest::Respond {
            request: 0,
            response: &[0x90],
        },
        HostRequest::Respond {
            request: u64::MAX,
            response: &[],
        },
    ]
}

/// The calls that open and use connections and event streams.
fn stream_requests() -> [HostRequest<'static>; 7] {
    [
        HostRequest::Connect {
            url: "wss://stream.example.com/trades",
            protocols: alloc::vec!["v2", "v1"],
            secrets: alloc::vec![SecretUse::Insert {
                secret: "listen-key",
                place: SecretPlace::Query("key"),
            }],
        },
        HostRequest::Connect {
            url: "",
            protocols: Vec::new(),
            secrets: Vec::new(),
        },
        HostRequest::Send {
            id: 3,
            message: SocketMessage::Text("subscribe $KEY"),
            secrets: alloc::vec![SecretUse::Insert {
                secret: "api-key",
                place: SecretPlace::Marker("$KEY"),
            }],
        },
        HostRequest::Send {
            id: u64::MAX,
            message: SocketMessage::Binary(&[0, 255]),
            secrets: Vec::new(),
        },
        HostRequest::Send {
            id: 0,
            message: SocketMessage::Text(""),
            secrets: Vec::new(),
        },
        HostRequest::EventStream {
            url: "https://stream.example.com/events",
            headers: alloc::vec![("authorization", "Bearer t"), ("last-event-id", "41")],
            secrets: alloc::vec![SecretUse::Insert {
                secret: "api-key",
                place: SecretPlace::Header("x-api-key"),
            }],
        },
        HostRequest::EventStream {
            url: "",
            headers: Vec::new(),
            secrets: Vec::new(),
        },
    ]
}

/// Text to measure at each weight token and at a number.
fn measure_requests() -> impl Iterator<Item = HostRequest<'static>> {
    WeightToken::ALL
        .map(Weight::Token)
        .into_iter()
        .chain([Weight::Number(650)])
        .map(|weight| HostRequest::MeasureText(run("Buy 100 →", weight)))
}

/// A run of `content` in the mono font at 13 pixels.
fn run(content: &'static str, weight: Weight) -> Run<'static> {
    Run {
        content,
        size: 13.0,
        font: Font::Token(FontToken::Mono),
        weight,
    }
}

fn error(kind: ErrorKind, message: &str) -> HostError {
    HostError {
        kind,
        message: message.into(),
    }
}

fn responses() -> Vec<HostResponse> {
    [
        HostResponse::Done,
        HostResponse::Pending { id: 0 },
        HostResponse::Pending { id: u64::MAX },
        HostResponse::Value(Vec::new()),
        HostResponse::Value(vec![0x94, 1, 2, 3, 0x90]),
    ]
    .into_iter()
    .chain(
        ErrorKind::ALL
            .into_iter()
            .map(|kind| HostResponse::Error(error(kind, "unknown host call"))),
    )
    .collect()
}

#[test]
fn requests_and_responses_round_trip() {
    for request in requests() {
        let bytes = request.encode().unwrap();
        assert_eq!(
            HostRequest::decode(&bytes),
            Ok(request.clone()),
            "{request:?}"
        );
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
    let kinds = ErrorKind::ALL.map(|kind| {
        let bytes = HostResponse::Error(error(kind, "")).encode().unwrap();
        bytes[2]
    });
    assert_eq!(
        kinds,
        [0, 1, 2, 3, 4],
        "denied, unknown call, too large, malformed, failed"
    );
    let log = HostRequest::Log {
        level: LogLevel::Warn,
        message: "hi",
    };
    assert_eq!(
        log.encode().unwrap(),
        [0x93, 0, 1, 0xa2, b'h', b'i'],
        "a log line"
    );
    let storage = [
        (
            HostRequest::StorageGet { key: "k" },
            &[0x92, 1, 0xa1, b'k'][..],
        ),
        (
            HostRequest::StorageSet {
                key: "k",
                value: &[7],
            },
            &[0x93, 2, 0xa1, b'k', 0xc4, 1, 7],
        ),
        (
            HostRequest::StorageDelete { key: "k" },
            &[0x92, 3, 0xa1, b'k'],
        ),
        (HostRequest::StorageKeys, &[0x91, 4]),
        (HostRequest::Forget { id: 9 }, &[0x92, 5, 9]),
    ];
    for (call, bytes) in storage {
        assert_eq!(call.encode().unwrap(), bytes, "{call:?}");
    }
    let answers = [
        (HostResponse::Done, &[0x91, 0][..]),
        (HostResponse::Pending { id: 9 }, &[0x92, 1, 9]),
        (
            HostResponse::Error(error(ErrorKind::Denied, "no")),
            &[0x93, 2, 0, 0xa2, b'n', b'o'],
        ),
        (HostResponse::Value(vec![7, 8]), &[0x92, 3, 0xc4, 2, 7, 8]),
    ];
    for (answer, bytes) in answers {
        assert_eq!(answer.encode().unwrap(), bytes, "{answer:?}");
    }
}

#[test]
fn measure_text_writes_a_resolved_font_as_its_token() {
    let mut label = run("abc", Weight::Number(400));
    let expected = HostRequest::MeasureText(label.clone()).encode().unwrap();
    label.font = achart_draw::theme::Theme::default().font(FontToken::Mono);
    assert_eq!(HostRequest::MeasureText(label).encode().unwrap(), expected);
}

#[test]
fn the_measure_text_layout_is_fixed() {
    let call = HostRequest::MeasureText(Run {
        content: "a",
        size: 2.0,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Number(400),
    });
    let mut expected = vec![0x95, 16, 0xa1, b'a', 0xca];
    expected.extend(2.0_f32.to_be_bytes());
    expected.extend([0x92, 1, 0xa7]);
    expected.extend(b"font.ui");
    expected.extend([0x92, 0, 0xcd, 1, 0x90]);
    assert_eq!(call.encode().unwrap(), expected);
}

#[test]
fn a_measure_text_call_with_the_wrong_fields_is_malformed() {
    let mut size = vec![0xca];
    size.extend(2.0_f32.to_be_bytes());
    let mut font = vec![0x92, 1, 0xa7];
    font.extend(b"font.ui");
    let call = |fields: u8, tail: &[&[u8]]| {
        let mut bytes = vec![0x90 + fields, 16, 0xa1, b'a'];
        for part in tail {
            bytes.extend(*part);
        }
        HostRequest::decode(&bytes)
            .map(|_| ())
            .map_err(|error| error.kind)
    };
    let weight: &[u8] = &[0x92, 0, 0xcd, 1, 0x90];
    assert_eq!(call(5, &[&size, &font, weight]), Ok(()), "the whole call");
    assert_eq!(
        call(4, &[&size, &font]),
        Err(ErrorKind::Malformed),
        "without a weight"
    );
    let unknown_font: &[u8] = &[0x92, 1, 0xa4, b'f', b'o', b'n', b't'];
    assert_eq!(
        call(5, &[&size, unknown_font, weight]),
        Err(ErrorKind::Malformed),
        "a font this build doesn't know"
    );
    assert_eq!(
        call(5, &[&[1], &font, weight]),
        Err(ErrorKind::Malformed),
        "a size that isn't an f32"
    );
}

#[test]
fn the_http_layout_is_fixed() {
    let request = HostRequest::Http {
        method: HttpMethod::Put,
        url: "u",
        headers: alloc::vec![("n", "v")],
        body: &[7],
        secrets: Vec::new(),
    };
    assert_eq!(
        request.encode().unwrap(),
        [
            0x96, 6, 3, 0xa1, b'u', 0x91, 0x92, 0xa1, b'n', 0xa1, b'v', 0xc4, 1, 7, 0x90
        ],
        "tag, method, URL, headers, body, secrets"
    );
}

#[test]
fn the_socket_layouts_are_fixed() {
    let connect = HostRequest::Connect {
        url: "u",
        protocols: alloc::vec!["p"],
        secrets: Vec::new(),
    };
    assert_eq!(
        connect.encode().unwrap(),
        [0x94, 7, 0xa1, b'u', 0x91, 0xa1, b'p', 0x90],
        "tag, URL, subprotocols, secrets"
    );
    for (message, bytes) in [
        (
            SocketMessage::Text("t"),
            &[0x94, 8, 5, 0x92, 0, 0xa1, b't', 0x90][..],
        ),
        (
            SocketMessage::Binary(&[7]),
            &[0x94, 8, 5, 0x92, 1, 0xc4, 1, 7, 0x90],
        ),
    ] {
        let send = HostRequest::Send {
            id: 5,
            message,
            secrets: Vec::new(),
        };
        assert_eq!(
            send.encode().unwrap(),
            bytes,
            "tag, id, message, secrets: {message:?}"
        );
    }
    let event_stream = HostRequest::EventStream {
        url: "u",
        headers: alloc::vec![("n", "v")],
        secrets: Vec::new(),
    };
    assert_eq!(
        event_stream.encode().unwrap(),
        [
            0x94, 9, 0xa1, b'u', 0x91, 0x92, 0xa1, b'n', 0xa1, b'v', 0x90
        ],
        "tag, URL, headers, secrets"
    );
}

/// Checks that each call in `cases` is refused as malformed, with what the decoder expected.
fn assert_malformed(cases: &[(&[u8], &str)]) {
    for (bytes, expected) in cases {
        assert_eq!(
            HostRequest::decode(bytes),
            Err(error(
                ErrorKind::Malformed,
                &alloc::format!("couldn't decode the host call: expected {expected}")
            )),
            "{bytes:x?}"
        );
    }
}

#[test]
fn a_connect_with_the_wrong_fields_is_malformed() {
    assert_malformed(&[
        (&[0x92, 7, 0xa0], "a connect call: an array of 4 at byte 0"),
        (
            &[0x94, 7, 0xa0, 0xa0, 0x90],
            "subprotocols: an array at byte 3",
        ),
        (
            &[0x94, 7, 0xa0, 0x91, 0, 0x90],
            "a subprotocol: a str at byte 4",
        ),
        (
            &[0x94, 7, 0xa0, 0x90, 0xa0],
            "secret uses: an array at byte 4",
        ),
    ]);
}

#[test]
fn a_send_with_the_wrong_fields_is_malformed() {
    assert_malformed(&[
        (
            &[0x95, 8, 0, 0x92, 0, 0xa0, 0x90, 0],
            "a send call: an array of 4 at byte 0",
        ),
        (
            &[0x94, 8, 0, 0x93, 0, 0xa0, 0, 0x90],
            "a socket message: [0, str] or [1, bin] at byte 3",
        ),
        (
            &[0x94, 8, 0, 0x92, 2, 0xa0, 0x90],
            "a socket message: [0, str] or [1, bin] at byte 4",
        ),
        (
            &[0x94, 8, 0, 0x92, 0, 0xc4, 0, 0x90],
            "a text message: a str at byte 5",
        ),
        (
            &[0x94, 8, 0, 0x92, 1, 0xa0, 0x90],
            "a binary message: a bin at byte 5",
        ),
        (
            &[0x94, 8, 0, 0x92, 0, 0xa0, 0xa0],
            "secret uses: an array at byte 6",
        ),
    ]);
}

#[test]
fn an_event_stream_with_the_wrong_fields_is_malformed() {
    assert_malformed(&[
        (
            &[0x95, 9, 0xa0, 0x90, 0x90, 0],
            "an event stream call: an array of 4 at byte 0",
        ),
        (
            &[0x94, 9, 0xa0, 0xa0, 0x90],
            "HTTP headers: an array at byte 3",
        ),
        (
            &[0x94, 9, 0xa0, 0x91, 0x91, 0xa0, 0x90],
            "an HTTP header: an array of 2 at byte 4",
        ),
        (
            &[0x94, 9, 0xa0, 0x90, 0xa0],
            "secret uses: an array at byte 4",
        ),
    ]);
}

#[test]
fn the_bus_layouts_are_fixed() {
    let publish = HostRequest::Publish {
        topic: "t",
        message: &[7],
    };
    assert_eq!(
        publish.encode().unwrap(),
        [0x93, 10, 0xa1, b't', 0xc4, 1, 7]
    );
    let subscribe = HostRequest::Subscribe { topic: "t" };
    assert_eq!(subscribe.encode().unwrap(), [0x92, 11, 0xa1, b't']);
}

#[test]
fn a_bus_call_with_the_wrong_fields_is_malformed() {
    assert_malformed(&[
        (&[0x92, 10, 0xa0], "a publish call: an array of 3 at byte 0"),
        (&[0x93, 10, 0, 0xc4, 0], "a topic: a str at byte 2"),
        (&[0x93, 10, 0xa0, 0xa0], "a message: a bin at byte 3"),
        (
            &[0x93, 11, 0xa0, 0],
            "a subscribe call: an array of 2 at byte 0",
        ),
        (&[0x92, 11, 0xc4, 0], "a topic: a str at byte 2"),
    ]);
}

#[test]
fn an_unknown_call_is_refused_as_unknown() {
    for (bytes, tag) in [
        (&[0x93, 63, 0, 0xa0][..], 63), // tag 63, with a log's fields
        (&[0x91, 0x7f], 127),           // tag 127, alone
    ] {
        assert_eq!(
            HostRequest::decode(bytes),
            Err(error(
                ErrorKind::UnknownCall,
                &alloc::format!("there's no host call with tag {tag}")
            )),
            "{bytes:x?}"
        );
    }
}

#[test]
fn a_known_call_with_the_wrong_fields_is_malformed() {
    let expected =
        "couldn't decode the host call: expected a log host call: an array of 3 at byte 0";
    for bytes in [
        &[0x92, 0, 0][..],      // a log of 2 fields
        &[0x94, 0, 0, 0xa0, 0], // a log of 4 fields
    ] {
        assert_eq!(
            HostRequest::decode(bytes),
            Err(error(ErrorKind::Malformed, expected)),
            "{bytes:x?}"
        );
    }
}

#[test]
fn a_storage_call_with_the_wrong_fields_is_malformed() {
    for (bytes, expected) in [
        (&[0x91, 1][..], "a storage get: an array of 2"),
        (&[0x92, 2, 0xa0], "a storage set: an array of 3"),
        (&[0x93, 3, 0xa0, 0], "a storage delete: an array of 2"),
        (&[0x92, 4, 0], "a storage keys call: an array of 1"),
    ] {
        assert_eq!(
            HostRequest::decode(bytes),
            Err(error(
                ErrorKind::Malformed,
                &alloc::format!("couldn't decode the host call: expected {expected} at byte 0")
            )),
            "{bytes:x?}"
        );
    }
    for (bytes, expected) in [
        (&[0x92, 1, 0][..], "a storage key: a str at byte 2"),
        (&[0x93, 2, 0xa0, 0xa0], "a stored value: a bin at byte 3"),
    ] {
        assert_eq!(
            HostRequest::decode(bytes),
            Err(error(
                ErrorKind::Malformed,
                &alloc::format!("couldn't decode the host call: expected {expected}")
            )),
            "{bytes:x?}"
        );
    }
}

#[test]
fn an_http_request_with_the_wrong_fields_is_malformed() {
    for (bytes, expected) in [
        (
            &[0x95, 6, 0, 0xa0, 0x90, 0xc4, 0][..],
            "an HTTP request: an array of 6 at byte 0",
        ),
        (
            &[0x96, 6, 6, 0xa0, 0x90, 0xc4, 0, 0x90],
            "an HTTP method: 0 to 5 at byte 2",
        ),
        (
            &[0x96, 6, 0, 0xa0, 0x91, 0x91, 0xa0, 0xc4, 0, 0x90],
            "an HTTP header: an array of 2 at byte 5",
        ),
        (
            &[0x96, 6, 0, 0xa0, 0x90, 0xa0, 0x90],
            "an HTTP body: a bin at byte 5",
        ),
        (
            &[0x96, 6, 0, 0xa0, 0x90, 0xc4, 0, 0xa0],
            "secret uses: an array at byte 7",
        ),
    ] {
        assert_eq!(
            HostRequest::decode(bytes),
            Err(error(
                ErrorKind::Malformed,
                &alloc::format!("couldn't decode the host call: expected {expected}")
            )),
            "{bytes:x?}"
        );
    }
}

#[test]
fn a_malformed_answer_is_refused() {
    for bytes in [
        &[0x91, 4][..],         // tag 4
        &[0x91, 3],             // a value without its bytes
        &[0x92, 0, 0],          // done with a field
        &[0x91, 1],             // pending without an id
        &[0x92, 2, 0xa0],       // an error without a kind, as ABI version 6 wrote it
        &[0x94, 2, 0, 0xa0, 0], // an error with a field too many
    ] {
        assert_eq!(
            HostResponse::decode(bytes),
            Err(DecodeError::Malformed {
                expected: "a host call's answer: tag 0 to 3, with its fields",
                at: 0,
            }),
            "{bytes:x?}"
        );
    }
}

#[test]
fn an_unknown_error_kind_is_refused_where_it_is() {
    assert_eq!(
        HostResponse::decode(&[0x93, 2, 5, 0xa0]),
        Err(DecodeError::Malformed {
            expected: "an error kind: 0 to 4",
            at: 2,
        })
    );
}

#[test]
fn an_unknown_level_is_refused_where_it_is() {
    assert_eq!(
        HostRequest::decode(&[0x93, 0, 5, 0xa0]),
        Err(error(
            ErrorKind::Malformed,
            "couldn't decode the host call: expected a log level: 0 to 4 at byte 2"
        ))
    );
}

#[test]
fn bytes_after_a_call_or_an_answer_are_refused() {
    assert_eq!(
        HostRequest::decode(&[0x93, 0, 0, 0xa0, 0]),
        Err(error(
            ErrorKind::Malformed,
            "couldn't decode the host call: the message is complete at byte 4, but more bytes follow"
        )),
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

#[test]
fn an_error_shows_its_message() {
    let shown: String = alloc::format!("{}", error(ErrorKind::Failed, "the disk is full"));
    assert_eq!(shown, "the disk is full");
}

#[test]
fn the_service_layouts_are_fixed() {
    let call = HostRequest::CallService {
        service: "s",
        request: &[7],
    };
    assert_eq!(call.encode().unwrap(), [0x93, 12, 0xa1, b's', 0xc4, 1, 7]);
    let serve = HostRequest::Serve { service: "s" };
    assert_eq!(serve.encode().unwrap(), [0x92, 13, 0xa1, b's']);
    let respond = HostRequest::Respond {
        request: 3,
        response: &[7],
    };
    assert_eq!(respond.encode().unwrap(), [0x93, 14, 3, 0xc4, 1, 7]);
    for request in [call, serve, respond] {
        assert_eq!(request.secrets(), None, "{request:?} carries no secrets");
    }
}

#[test]
fn the_handle_commands_layout_is_fixed() {
    let handle = HostRequest::HandleCommands;
    assert_eq!(handle.encode().unwrap(), [0x91, 15]);
    assert_eq!(HostRequest::decode(&[0x91, 15]), Ok(handle.clone()));
    assert_eq!(handle.secrets(), None, "it carries no secrets");
    assert_malformed(&[(
        &[0x92, 15, 0],
        "a handle commands call: an array of 1 at byte 0",
    )]);
}

#[test]
fn the_command_state_layout_is_fixed() {
    let on = HostRequest::CommandState {
        command: "x",
        on: true,
    };
    assert_eq!(on.encode().unwrap(), [0x93, 34, 0xa1, b'x', 0xc3]);
    let off = HostRequest::CommandState {
        command: "x",
        on: false,
    };
    assert_eq!(off.encode().unwrap(), [0x93, 34, 0xa1, b'x', 0xc2]);
    for request in [on, off] {
        let bytes = request.encode().unwrap();
        assert_eq!(HostRequest::decode(&bytes), Ok(request.clone()));
        assert_eq!(request.secrets(), None, "it carries no secrets");
    }
    assert_malformed(&[
        (
            &[0x92, 34, 0xa1, b'x'],
            "a command state call: an array of 3 at byte 0",
        ),
        (&[0x93, 34, 0, 0xc3], "a command's id: a str at byte 2"),
        (
            &[0x93, 34, 0xa1, b'x', 1],
            "whether the command is on: a bool at byte 4",
        ),
    ]);
}

#[test]
fn the_command_availability_layout_is_fixed() {
    for (availability, tag) in Availability::ALL.into_iter().zip(0..) {
        let request = HostRequest::CommandAvailability {
            command: "x",
            availability,
        };
        let bytes = request.encode().unwrap();
        assert_eq!(bytes, [0x93, 37, 0xa1, b'x', tag], "{availability:?}");
        assert_eq!(HostRequest::decode(&bytes), Ok(request.clone()));
        assert_eq!(request.secrets(), None, "it carries no secrets");
    }
    assert_malformed(&[
        (
            &[0x92, 37, 0xa1, b'x'],
            "a command availability call: an array of 3 at byte 0",
        ),
        (&[0x93, 37, 0, 0], "a command's id: a str at byte 2"),
        (
            &[0x93, 37, 0xa1, b'x', 3],
            "an availability: 0 enabled, 1 disabled or 2 hidden at byte 4",
        ),
    ]);
}

#[test]
fn the_write_clipboard_layout_is_fixed() {
    let request = HostRequest::WriteClipboard { text: "ab" };
    let bytes = request.encode().unwrap();
    assert_eq!(bytes, [0x92, 35, 0xa2, b'a', b'b']);
    assert_eq!(HostRequest::decode(&bytes), Ok(request.clone()));
    assert_eq!(request.secrets(), None, "it carries no secrets");
    assert_malformed(&[
        (
            &[0x93, 35, 0xa1, b'x', 0],
            "a clipboard write: an array of 2 at byte 0",
        ),
        (&[0x92, 35, 1], "the text to copy: a str at byte 2"),
    ]);
}

#[test]
fn a_service_call_with_the_wrong_fields_is_malformed() {
    assert_malformed(&[
        (&[0x92, 12, 0xa0], "a service call: an array of 3 at byte 0"),
        (&[0x93, 12, 0, 0xc4, 0], "a service: a str at byte 2"),
        (&[0x93, 12, 0xa0, 0xa0], "a request: a bin at byte 3"),
        (
            &[0x93, 13, 0xa0, 0],
            "a serve call: an array of 2 at byte 0",
        ),
        (&[0x92, 13, 0xc4, 0], "a service: a str at byte 2"),
        (&[0x92, 14, 0], "a respond call: an array of 3 at byte 0"),
        (
            &[0x93, 14, 0xa0, 0xc4, 0],
            "a request's id: an integer at byte 2",
        ),
        (&[0x93, 14, 0, 0xa0], "a response: a bin at byte 3"),
    ]);
}

#[test]
fn abi_11_numbers_every_host_call_and_answer_once() {
    let mut calls = vec![
        super::LOG,
        super::STORAGE_GET,
        super::STORAGE_SET,
        super::STORAGE_DELETE,
        super::STORAGE_KEYS,
        super::FORGET,
        super::HTTP,
        super::CONNECT,
        super::SEND,
        super::EVENT_STREAM,
        super::PUBLISH,
        super::SUBSCRIBE,
        super::CALL_SERVICE,
        super::SERVE,
        super::RESPOND,
        super::HANDLE_COMMANDS,
        super::MEASURE_TEXT,
    ];
    calls.extend(crate::shell::call::OPEN_WINDOW..=crate::shell::call::OPEN_PALETTE);
    calls.extend([
        super::COMMAND_STATE,
        super::WRITE_CLIPBOARD,
        crate::shell::call::SET_CHART_TYPE,
        super::COMMAND_AVAILABILITY,
        super::CONNECTION_STATE,
        crate::shell::call::SET_ACTIVE_TOOL,
        super::QUOTED_ENTRIES,
        super::REPORT_QUOTES,
        super::STORAGE_CLAIM,
        super::REQUEST_ORDER,
        super::CAN_ORDER,
    ]);
    calls.sort_unstable();
    assert_eq!(calls, (0..=44).collect::<Vec<u64>>(), "host calls");
    let answers = [super::DONE, super::PENDING, super::ERROR, super::VALUE];
    assert_eq!(answers, [0, 1, 2, 3], "answers");
}

#[test]
fn the_quotes_calls_layouts_are_fixed() {
    let entries = HostRequest::QuotedEntries;
    assert_eq!(entries.encode().unwrap(), [0x91, 40]);
    assert_eq!(HostRequest::decode(&[0x91, 40]), Ok(entries.clone()));
    assert_eq!(entries.secrets(), None, "it carries no secrets");
    let report = HostRequest::ReportQuotes { report: b"ab" };
    let bytes = [0x92, 41, 0xc4, 2, b'a', b'b'];
    assert_eq!(report.encode().unwrap(), bytes);
    assert_eq!(HostRequest::decode(&bytes), Ok(report.clone()));
    assert_eq!(report.secrets(), None, "it carries no secrets");
    assert_malformed(&[
        (
            &[0x92, 40, 0],
            "a quoted entries call: an array of 1 at byte 0",
        ),
        (&[0x91, 41], "a report quotes call: an array of 2 at byte 0"),
        (&[0x92, 41, 0], "a report of quotes: a bin at byte 2"),
    ]);
}

#[test]
fn the_storage_claim_layout_is_fixed() {
    let claim = HostRequest::StorageClaim { name: "ab" };
    let bytes = [0x92, 42, 0xa2, b'a', b'b'];
    assert_eq!(claim.encode().unwrap(), bytes);
    assert_eq!(HostRequest::decode(&bytes), Ok(claim.clone()));
    assert_eq!(claim.secrets(), None, "it carries no secrets");
    assert_malformed(&[
        (&[0x91, 42], "a storage claim: an array of 2 at byte 0"),
        (&[0x92, 42, 0], "a claimed name: a str at byte 2"),
    ]);
}

#[test]
fn the_connection_state_layout_is_fixed() {
    use super::ConnectionState::{Connected, Connecting, Error, Offline, Reconnecting};
    for (tag, state) in [
        (0, Connected),
        (1, Connecting),
        (2, Reconnecting),
        (3, Offline),
        (4, Error),
    ] {
        let request = HostRequest::ConnectionState(state);
        let bytes = request.encode().unwrap();
        assert_eq!(bytes, [0x92, 38, tag], "{state:?}");
        assert_eq!(HostRequest::decode(&bytes), Ok(request.clone()));
        assert_eq!(request.secrets(), None, "it carries no secrets");
    }
    assert_malformed(&[
        (
            &[0x93, 38, 0, 0],
            "a connection state call: an array of 2 at byte 0",
        ),
        (
            &[0x92, 38, 5],
            "a connection state: 0 connected, 1 connecting, 2 reconnecting, 3 offline or 4 \
             error at byte 2",
        ),
    ]);
}
