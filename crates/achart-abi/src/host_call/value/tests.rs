use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Debug;

use achart_draw::text::{Boundary, Metrics};

use super::CallValue;
use crate::DecodeError;
use crate::ServiceRequest;

fn round_trip<T: CallValue + PartialEq + Debug>(value: &T) {
    let bytes = value.encode().unwrap();
    assert_eq!(T::decode(&bytes).as_ref(), Ok(value), "{value:?}");
}

#[test]
fn values_round_trip() {
    round_trip(&());
    round_trip(&true);
    round_trip(&false);
    round_trip(&None::<Vec<u8>>);
    round_trip(&Some(Vec::<u8>::new()));
    round_trip(&Some(vec![1_u8, 2, 3]));
    round_trip(&Vec::<u8>::new());
    round_trip(&vec![0_u8, 255]);
    round_trip(&Vec::<String>::new());
    round_trip(&vec![String::from("a"), String::new(), String::from("ünï")]);
    round_trip(&ServiceRequest {
        id: 0,
        request: Vec::new(),
    });
    round_trip(&ServiceRequest {
        id: u64::MAX,
        request: vec![0x91, 1],
    });
}

#[test]
fn the_layout_is_fixed() {
    assert_eq!(().encode().unwrap(), [0xc0], "nothing is nil");
    assert_eq!(None::<Vec<u8>>.encode().unwrap(), [0xc0], "no value is nil");
    assert_eq!(true.encode().unwrap(), [0xc3], "a bool is a bool");
    assert_eq!(
        Some(vec![7_u8]).encode().unwrap(),
        [0xc4, 1, 7],
        "a value is a bin"
    );
    assert_eq!(
        vec![7_u8].encode().unwrap(),
        [0xc4, 1, 7],
        "a message is a bin"
    );
    assert_eq!(
        vec![String::from("k")].encode().unwrap(),
        [0x91, 0xa1, b'k'],
        "keys are an array of str"
    );
    assert_eq!(
        ServiceRequest {
            id: 2,
            request: vec![7],
        }
        .encode()
        .unwrap(),
        [0x92, 2, 0xc4, 1, 7],
        "a service request is [id, request: bin]"
    );
}

#[test]
fn a_malformed_service_request_is_refused() {
    for (bytes, expected, at) in [
        (&[0x91, 0][..], "a service request: an array of 2", 0),
        (&[0x92, 0xa0, 0xc4, 0], "a request's id: an integer", 1),
        (&[0x92, 0, 0xa0], "a request: a bin", 2),
    ] {
        assert_eq!(
            ServiceRequest::decode(bytes),
            Err(DecodeError::Malformed { expected, at }),
            "{expected}"
        );
    }
    assert_eq!(
        ServiceRequest::decode(&[0x92, 0, 0xc4, 0, 0xc0]),
        Err(DecodeError::TrailingBytes { at: 4 })
    );
}

#[test]
fn an_empty_value_is_told_apart_from_none() {
    assert_eq!(
        Option::<Vec<u8>>::decode(&[0xc4, 0]),
        Ok(Some(Vec::new())),
        "an empty bin"
    );
}

#[test]
fn a_value_of_another_type_is_refused() {
    assert_eq!(
        <()>::decode(&[0x90]),
        Err(DecodeError::Malformed {
            expected: "nothing: nil",
            at: 0
        }),
        "a list for nothing"
    );
    assert_eq!(
        Option::<Vec<u8>>::decode(&[0xa1, b'x']),
        Err(DecodeError::Malformed {
            expected: "a stored value: a bin or nil",
            at: 0
        }),
        "a str for a stored value"
    );
    assert_eq!(
        bool::decode(&[1]),
        Err(DecodeError::Malformed {
            expected: "whether the node holds the name: a bool",
            at: 0
        }),
        "a number for a claim"
    );
    assert_eq!(
        Vec::<String>::decode(&[0xc0]),
        Err(DecodeError::Malformed {
            expected: "a list of strings: an array",
            at: 0
        }),
        "nil for keys"
    );
    assert_eq!(
        Vec::<String>::decode(&[0x91, 0xc4, 0]),
        Err(DecodeError::Malformed {
            expected: "a string in a list: a str",
            at: 1
        }),
        "a bin in the keys"
    );
}

#[test]
fn bytes_after_a_value_are_refused() {
    assert_eq!(
        bool::decode(&[0xc3, 0]),
        Err(DecodeError::TrailingBytes { at: 1 })
    );
    assert_eq!(
        <()>::decode(&[0xc0, 0]),
        Err(DecodeError::TrailingBytes { at: 1 })
    );
    assert_eq!(
        Option::<Vec<u8>>::decode(&[0xc0, 0]),
        Err(DecodeError::TrailingBytes { at: 1 })
    );
    assert_eq!(
        Option::<Vec<u8>>::decode(&[0xc4, 0, 0]),
        Err(DecodeError::TrailingBytes { at: 2 })
    );
    assert_eq!(
        Vec::<String>::decode(&[0x90, 0]),
        Err(DecodeError::TrailingBytes { at: 1 })
    );
}

fn metrics(offsets: &[usize]) -> Metrics {
    Metrics {
        advance: 21.5,
        ascent: 9.0,
        descent: 3.25,
        boundaries: offsets
            .iter()
            .zip([0.0, 6.5, 13.0, 21.5])
            .map(|(&offset, x)| Boundary { offset, x })
            .collect(),
    }
}

#[test]
fn metrics_round_trip() {
    round_trip(&Metrics::default());
    round_trip(&metrics(&[0, 1, 3, 4]));
}

#[test]
fn the_metrics_layout_is_fixed() {
    let value = Metrics {
        advance: 1.0,
        ascent: 2.0,
        descent: 0.0,
        boundaries: vec![Boundary { offset: 3, x: 1.0 }],
    };
    let f32 = |value: f32| {
        let mut bytes = vec![0xca];
        bytes.extend(value.to_be_bytes());
        bytes
    };
    let mut expected = vec![0x94];
    expected.extend(f32(1.0));
    expected.extend(f32(2.0));
    expected.extend(f32(0.0));
    expected.extend([0x91, 0x92, 3]);
    expected.extend(f32(1.0));
    assert_eq!(value.encode().unwrap(), expected);
}

#[test]
fn boundaries_whose_offsets_dont_rise_are_refused() {
    let at = |value: &Metrics| {
        // The first boundary starts after the array, the three f32s and the list's length.
        let first = 1 + 3 * 5 + 1;
        let bytes = value.encode().unwrap();
        Metrics::decode(&bytes).map_err(|error| match error {
            DecodeError::Malformed { expected, at } => (expected, at - first),
            other @ (DecodeError::InvalidDataset(_) | DecodeError::TrailingBytes { .. }) => {
                panic!("{other:?}")
            }
        })
    };
    let expected = "a boundary's offset: past the one before";
    // Each boundary is 1 + 1 + 5 bytes: an array, an offset under 128 and an f32.
    assert_eq!(
        at(&metrics(&[0, 1, 1, 4])),
        Err((expected, 2 * 7 + 1)),
        "a repeat"
    );
    assert_eq!(
        at(&metrics(&[0, 3, 2, 4])),
        Err((expected, 2 * 7 + 1)),
        "a fall"
    );
    assert!(at(&metrics(&[5, 6, 7, 8])).is_ok(), "any first offset");
}

#[test]
fn an_id_is_an_integer() {
    round_trip(&0_u64);
    round_trip(&u64::MAX);
    assert_eq!(7_u64.encode().unwrap(), [7]);
    assert_eq!(300_u64.encode().unwrap(), [0xcd, 1, 44]);
    assert_eq!(
        u64::decode(&[0xc0]),
        Err(DecodeError::Malformed {
            expected: "an id: an integer",
            at: 0
        })
    );
    assert_eq!(
        u64::decode(&[7, 0]),
        Err(DecodeError::TrailingBytes { at: 1 })
    );
}
