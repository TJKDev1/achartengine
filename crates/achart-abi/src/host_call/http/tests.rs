use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{HttpMethod, HttpResponse};
use crate::{CallValue, DecodeError};

fn response(status: u16) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![
            (String::from("content-type"), String::from("text/plain")),
            (String::from("set-cookie"), String::from("a=1")),
            (String::from("set-cookie"), String::from("b=2")),
        ],
        body: b"ok".to_vec(),
    }
}

#[test]
fn responses_round_trip() {
    for value in [
        response(100),
        response(200),
        response(599),
        HttpResponse {
            status: 204,
            headers: Vec::new(),
            body: Vec::new(),
        },
    ] {
        let bytes = value.encode().unwrap();
        assert_eq!(HttpResponse::decode(&bytes), Ok(value.clone()), "{value:?}");
    }
}

#[test]
fn the_layout_is_fixed() {
    let value = HttpResponse {
        status: 200,
        headers: vec![(String::from("n"), String::from("v"))],
        body: vec![7],
    };
    assert_eq!(
        value.encode().unwrap(),
        [
            0x93, 0xcc, 200, 0x91, 0x92, 0xa1, b'n', 0xa1, b'v', 0xc4, 1, 7
        ],
        "status, headers, body"
    );
    let tags = HttpMethod::ALL.map(HttpMethod::tag);
    assert_eq!(
        tags,
        [0, 1, 2, 3, 4, 5],
        "GET, HEAD, POST, PUT, PATCH, DELETE"
    );
}

#[test]
fn methods_have_their_http_names_and_only_some_take_a_body() {
    let names = HttpMethod::ALL.map(HttpMethod::name);
    assert_eq!(names, ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]);
    let bodies = HttpMethod::ALL.map(HttpMethod::takes_body);
    assert_eq!(
        bodies,
        [false, false, true, true, true, true],
        "GET and HEAD take no body"
    );
}

#[test]
fn a_status_outside_100_to_599_is_refused() {
    for status in [0_u16, 99, 600, u16::MAX] {
        let bytes = response(status).encode().unwrap();
        assert_eq!(
            HttpResponse::decode(&bytes),
            Err(DecodeError::Malformed {
                expected: "an HTTP status: 100 to 599",
                at: 1
            }),
            "status {status}"
        );
    }
    assert_eq!(
        HttpResponse::decode(&[0x93, 0xce, 0, 1, 0, 0, 0x90, 0xc4, 0]),
        Err(DecodeError::Malformed {
            expected: "an HTTP status: 100 to 599",
            at: 1
        }),
        "a status past u16, 65536"
    );
}

#[test]
fn every_truncated_response_is_an_error() {
    let bytes = response(200).encode().unwrap();
    for len in 0..bytes.len() {
        assert!(HttpResponse::decode(&bytes[..len]).is_err(), "{len} bytes");
    }
    assert_eq!(
        HttpResponse::decode(&[bytes.as_slice(), &[0]].concat()),
        Err(DecodeError::TrailingBytes { at: bytes.len() }),
        "a byte too many"
    );
}
