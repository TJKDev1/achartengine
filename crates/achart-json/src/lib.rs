//! JSON value tree, parser and writer of AChartEngine (ADR 0035, ADR 0074).
//!
//! The engine has no serialization library, and `workspace.json` and the developer control
//! channel need only plain JSON (RFC 8259). Numbers keep the text they were written as, so an
//! `i64` or a `u64` reads back exactly, beyond the 2^53 an `f64` holds. Object members stay in
//! the order they were written.
//!
//! [`parse`] reads one value from UTF-8 text (skipping a leading byte-order mark), nested at
//! most [`MAX_DEPTH`] levels deep, and refuses duplicate keys in an object. [`write()`] formats a
//! value with two spaces of indent per level and a trailing newline, and [`write_compact`] puts a
//! value on one line with no trailing newline.
//!
//! ```
//! use achart_json::{parse, write, write_compact};
//!
//! let value = parse(r#"{"version": 1, "tags": ["a", "b"]}"#)?;
//! assert_eq!(
//!     write(&value),
//!     "{\n  \"version\": 1,\n  \"tags\": [\"a\", \"b\"]\n}\n"
//! );
//! assert_eq!(write_compact(&value), r#"{"version":1,"tags":["a","b"]}"#);
//! # Ok::<(), achart_json::SyntaxError>(())
//! ```
//!
//! The crate is `no_std` + `alloc` under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod parse;
mod write;

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

pub use parse::{MAX_DEPTH, parse};
pub use write::{write, write_compact};

/// A JSON value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Json {
    /// JSON `null`.
    Null,
    /// A boolean, `true` or `false`.
    Bool(bool),
    /// A number as it was written. [`parse`] checks it against JSON's grammar; callers that
    /// build a value directly are responsible for valid number text.
    Number(String),
    /// A string.
    Str(String),
    /// An ordered list of values.
    Array(Vec<Json>),
    /// Object members in the order they were written. [`parse`] refuses a name used twice in
    /// one object.
    Object(Vec<(String, Json)>),
}

/// Why a text isn't JSON: what was expected at byte `at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    /// The byte offset of the problem, counted from 0.
    pub at: usize,
    /// What should have been there.
    pub expected: &'static str,
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected {} at byte {}", self.expected, self.at)
    }
}

impl core::error::Error for SyntaxError {}

#[cfg(test)]
mod tests;
