use super::{DecodeError, TooLarge};
use achart_core::DatasetError;
use alloc::string::ToString;

#[test]
fn errors_explain_themselves() {
    let cases = [
        (
            DecodeError::Malformed {
                expected: "a str",
                at: 3,
            }
            .to_string(),
            "expected a str at byte 3",
        ),
        (
            DecodeError::InvalidDataset(DatasetError::KeyNotFound {
                column: "time".into(),
            })
            .to_string(),
            "invalid dataset: no column named `time` for the key",
        ),
        (
            DecodeError::TrailingBytes { at: 9 }.to_string(),
            "the message is complete at byte 9, but more bytes follow",
        ),
        (
            TooLarge.to_string(),
            "the message has a length past u32::MAX",
        ),
    ];
    for (actual, expected) in cases {
        assert_eq!(actual, expected);
    }
}
