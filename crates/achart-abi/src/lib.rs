//! Wire format of the AChartEngine plugin ABI (ADR 0001).
//!
//! The host and a plugin exchange MessagePack messages through plugin memory. This crate
//! encodes and decodes them, so the host (`achart-host`) and plugins agree on every byte without
//! a plugin linking the host. A compute plugin answers two [`Request`]s:
//!
//! - **Init**, with the node's settings, once after the plugin is loaded. The plugin answers
//!   with its ports, [`Response::Ports`], or [`Response::Error`].
//! - **Update**, with the step's time and the changes on each input port since the last update
//!   (DESIGN §6.3). The plugin answers with its changes per output port,
//!   [`Response::Changes`], or [`Response::Error`].
//!
//! Only changes cross the boundary. A plugin keeps its own copy of each input by applying them,
//! the way the graph keeps its copy of each output.
//!
//! # Layout
//!
//! Every message is an array whose first element is a tag. Lengths and counts are MessagePack
//! integers, and so are times (milliseconds, [`Timestamp`](achart_core::Timestamp)).
//!
//! | Value | Encoding |
//! |-------|----------|
//! | Init | `[0, abi_version, settings: bin]` |
//! | Update | `[1, now, starting_over: bool, [[change, ...] per input]]` |
//! | Ports | `[0, [schema, ...] inputs, [schema, ...] outputs]` |
//! | Changes | `[1, [[change, ...] per output]]` |
//! | Error | `[2, message: str]` |
//! | Change | `[0, dataset]` reset, `[1, dataset]` append, `[2, dataset]` update last, `[3, start, end, dataset]` revise |
//! | Schema | `[[[name, type], ...], key type or nil]` |
//! | Dataset | `[[[name, type, values], ...], key name or nil]` |
//! | Type | `0` f64, `1` i64, `2` timestamp, `3` str, `4` bool |
//!
//! Column values are raw little-endian arrays in a `bin`, so a column crosses as one copy:
//! 8 bytes a row for `f64`, `i64` and timestamps, and a byte of 0 or 1 a row for `bool`. A `str`
//! column is `[[string, ...] dictionary, codes: bin]`, with a little-endian `u32` code a row.
//!
//! Decoding reads bytes the other side wrote, so it checks everything and returns an error
//! instead of panicking, and never reserves room for values the input claims but lacks. It
//! also turns every NaN
//! into the same NaN, so plugins can't make runs differ through NaN bit patterns (ADR 0005).
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod data;
mod message;
mod read;
mod write;

pub use message::{ABI_VERSION, Request, Response, encode_init, encode_update};

use achart_core::DatasetError;
use core::fmt;

/// Why bytes couldn't be decoded as a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The value at byte `at` isn't the one the layout has there.
    Malformed {
        /// What the layout has there, such as "an array of 2 fields".
        expected: &'static str,
        /// The offset of the value from the start of the message.
        at: usize,
    },
    /// A column's values don't make a valid dataset, such as an unsorted key.
    InvalidDataset(DatasetError),
    /// The message ends at byte `at`, but the bytes go on.
    TrailingBytes {
        /// The offset of the first byte after the message.
        at: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { expected, at } => write!(f, "expected {expected} at byte {at}"),
            Self::InvalidDataset(error) => write!(f, "invalid dataset: {error}"),
            Self::TrailingBytes { at } => write!(f, "the message ends at byte {at}, but goes on"),
        }
    }
}

impl core::error::Error for DecodeError {}

/// A message holds a string, a column or a list longer than `u32::MAX`, which MessagePack can't
/// encode. Plugin memory is 32-bit, so such a message wouldn't fit in a plugin anyway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLarge;

impl fmt::Display for TooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the message has a length past u32::MAX")
    }
}

impl core::error::Error for TooLarge {}

#[cfg(test)]
mod tests {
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
                "the message ends at byte 9, but goes on",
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
}
