use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Debug;

use super::CallValue;
use crate::DecodeError;

fn round_trip<T: CallValue + PartialEq + Debug>(value: &T) {
    let bytes = value.encode().unwrap();
    assert_eq!(T::decode(&bytes).as_ref(), Ok(value), "{value:?}");
}

#[test]
fn values_round_trip() {
    round_trip(&());
    round_trip(&None::<Vec<u8>>);
    round_trip(&Some(Vec::<u8>::new()));
    round_trip(&Some(vec![1_u8, 2, 3]));
    round_trip(&Vec::<u8>::new());
    round_trip(&vec![0_u8, 255]);
    round_trip(&Vec::<String>::new());
    round_trip(&vec![String::from("a"), String::new(), String::from("ünï")]);
}

#[test]
fn the_layout_is_fixed() {
    assert_eq!(().encode().unwrap(), [0xc0], "nothing is nil");
    assert_eq!(None::<Vec<u8>>.encode().unwrap(), [0xc0], "no value is nil");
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
