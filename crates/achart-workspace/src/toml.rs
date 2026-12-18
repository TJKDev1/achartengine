//! Shared TOML-dialect reader and writer for share files and `preferences.toml` (ADR 0056,
//! ADR 0062).
//!
//! Each non-blank, non-comment line is either a `[section.path]` table header or a `key = value`
//! entry, where keys and section paths are dot-separated bare (`A-Za-z0-9_-`) or double-quoted
//! segments, and values are booleans, signed 64-bit integers, `f64` floats (including `inf`,
//! `-inf` and `nan`), double-quoted strings with TOML escapes, or single-line arrays.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;

use achart_abi::Setting;

/// Maximum dot-separated segments in one section header or key path.
pub const MAX_KEY_SEGMENTS: usize = 16;

/// Maximum nesting depth for inline arrays.
pub const MAX_ARRAY_DEPTH: usize = 4;

/// Maximum elements in one inline array.
pub const MAX_ARRAY_ITEMS: usize = 1024;

/// One segment of a bare, quoted or dotted key or section path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeySegment {
    /// The unescaped segment text.
    pub text: String,
    /// Whether the segment appeared in double quotes.
    pub quoted: bool,
}

impl KeySegment {
    /// A bare (unquoted) key segment.
    #[must_use]
    pub fn bare(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            quoted: false,
        }
    }

    /// A quoted key segment.
    #[must_use]
    pub fn quoted(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            quoted: true,
        }
    }
}

/// A value parsed from one entry in the TOML dialect.
#[derive(Clone, Debug, PartialEq)]
pub enum TomlValue {
    /// `true` or `false`.
    Bool(bool),
    /// A signed 64-bit integer.
    Int(i64),
    /// A floating-point number, including `inf`, `-inf` and `nan`.
    F64(f64),
    /// An unescaped double-quoted string.
    Str(String),
    /// A single-line `[...]` array of values.
    Array(Vec<TomlValue>),
}

impl TomlValue {
    /// Converts a scalar value into a [`Setting`], returning `None` for arrays.
    #[must_use]
    pub fn to_setting(&self) -> Option<Setting> {
        match self {
            Self::Bool(flag) => Some(Setting::Bool(*flag)),
            Self::Int(int) => Some(Setting::Int(*int)),
            Self::F64(num) => Some(Setting::F64(*num)),
            Self::Str(text) => Some(Setting::Str(text.clone())),
            Self::Array(_) => None,
        }
    }

    /// Builds a scalar value from a [`Setting`].
    #[must_use]
    pub fn from_setting(setting: &Setting) -> Self {
        match setting {
            Setting::Bool(flag) => Self::Bool(*flag),
            Setting::Int(int) => Self::Int(*int),
            Setting::F64(num) => Self::F64(*num),
            Setting::Str(text) => Self::Str(text.clone()),
        }
    }

    /// The string inside [`TomlValue::Str`], if this value is one.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            Self::Bool(_) | Self::Int(_) | Self::F64(_) | Self::Array(_) => None,
        }
    }

    /// The integer inside [`TomlValue::Int`], if this value is one.
    #[must_use]
    pub const fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(int) => Some(*int),
            Self::Bool(_) | Self::F64(_) | Self::Str(_) | Self::Array(_) => None,
        }
    }

    /// The elements inside [`TomlValue::Array`], if this value is one.
    #[must_use]
    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(items) => Some(items),
            Self::Bool(_) | Self::Int(_) | Self::F64(_) | Self::Str(_) => None,
        }
    }
}

/// One parsed section header or `key = value` entry.
#[derive(Clone, Debug, PartialEq)]
pub enum TomlLine {
    /// A `[segment.segment]` table header.
    Section(Vec<KeySegment>),
    /// A `key = value` assignment, with one or more dot-separated key segments.
    Entry {
        /// The key segments from left to right.
        key: Vec<KeySegment>,
        /// The parsed value.
        value: TomlValue,
    },
}

/// What one physical line of input parsed as.
#[derive(Clone, Debug, PartialEq)]
pub enum LineEvent {
    /// Empty, whitespace-only or `#` comment line.
    Blank,
    /// The line contains invalid UTF-8 bytes.
    NotUtf8,
    /// The line starts with `[` but isn't a valid section header.
    InvalidSection,
    /// The line isn't a valid `key = value` entry.
    InvalidEntry,
    /// A parsed section header or entry.
    Line(TomlLine),
}

/// Iterates over the 1-based line numbers and [`LineEvent`]s of `bytes`.
///
/// Strips a leading UTF-8 byte order mark (`U+FEFF`) when present and trims `\r` from CRLF lines.
pub fn parse_bytes(bytes: &[u8]) -> impl Iterator<Item = (usize, LineEvent)> + '_ {
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    (1..)
        .zip(bytes.split(|&byte| byte == b'\n'))
        .map(|(line, raw)| {
            let Ok(text) = core::str::from_utf8(raw) else {
                return (line, LineEvent::NotUtf8);
            };
            (line, parse_line(text))
        })
}

/// Parses one UTF-8 line of the TOML dialect.
#[must_use]
pub fn parse_line(text: &str) -> LineEvent {
    let content = text.trim();
    if content.is_empty() || content.starts_with('#') {
        return LineEvent::Blank;
    }
    if content.starts_with('[') {
        parse_header(content).map_or(LineEvent::InvalidSection, |header| {
            LineEvent::Line(TomlLine::Section(header))
        })
    } else {
        parse_entry(content).map_or(LineEvent::InvalidEntry, |(key, value)| {
            LineEvent::Line(TomlLine::Entry { key, value })
        })
    }
}

/// Formats `name` as a bare key if all characters are ASCII letters, digits, `-` or `_`, or as a
/// double-quoted string otherwise.
#[must_use]
pub fn format_key(name: &str) -> String {
    if !name.is_empty() && name.chars().all(is_bare) {
        name.into()
    } else {
        format_string(name)
    }
}

/// Formats `text` as a double-quoted TOML string, escaping `"`, `\`, line breaks, tabs and
/// control characters.
#[must_use]
pub fn format_string(text: &str) -> String {
    let mut quoted = String::from('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            c if c.is_control() => {
                // Writing into a String cannot fail.
                let _infallible = write!(quoted, "\\u{:04x}", u32::from(c));
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Formats `value` as a TOML float, always carrying a decimal point, exponent or `inf`/`nan`.
#[must_use]
pub fn format_float(value: f64) -> String {
    if value.is_nan() {
        "nan".into()
    } else if value.is_infinite() {
        value.to_string()
    } else {
        // Debug prints the shortest digits that round-trip, keeping `.0` on whole numbers.
        format!("{value:?}")
    }
}

/// Formats a [`Setting`] in the TOML dialect.
#[must_use]
pub fn format_setting(value: &Setting) -> String {
    match value {
        Setting::Bool(flag) => flag.to_string(),
        Setting::Int(int) => int.to_string(),
        Setting::F64(num) => format_float(*num),
        Setting::Str(text) => format_string(text),
    }
}

/// Formats a [`TomlValue`] in the TOML dialect.
#[must_use]
pub fn format_value(value: &TomlValue) -> String {
    match value {
        TomlValue::Bool(flag) => flag.to_string(),
        TomlValue::Int(int) => int.to_string(),
        TomlValue::F64(num) => format_float(*num),
        TomlValue::Str(text) => format_string(text),
        TomlValue::Array(items) => {
            let mut out = String::from('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                out.push_str(&format_value(item));
            }
            out.push(']');
            out
        }
    }
}

/// Parses a `[segment.segment]` header line, allowing surrounding whitespace and a `#` comment.
fn parse_header(line: &str) -> Option<Vec<KeySegment>> {
    let inner = line.strip_prefix('[')?.trim_start();
    let (segments, rest) = take_key_path(inner)?;
    let rest = rest.trim_start().strip_prefix(']')?.trim_start();
    is_line_end(rest).then_some(segments)
}

/// Parses a `key = value` line, allowing surrounding whitespace and a `#` comment.
fn parse_entry(line: &str) -> Option<(Vec<KeySegment>, TomlValue)> {
    let (key, rest) = take_key_path(line)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let (value, rest) = take_value(rest, 0)?;
    is_line_end(rest.trim_start()).then_some((key, value))
}

/// Parses one or more dot-separated bare or quoted key segments.
fn take_key_path(text: &str) -> Option<(Vec<KeySegment>, &str)> {
    let (first, mut rest) = take_key_segment(text)?;
    let mut segments = Vec::with_capacity(2);
    segments.push(first);
    while let Some(after_dot) = rest.trim_start().strip_prefix('.') {
        if segments.len() >= MAX_KEY_SEGMENTS {
            return None;
        }
        let (segment, tail) = take_key_segment(after_dot.trim_start())?;
        segments.push(segment);
        rest = tail;
    }
    Some((segments, rest))
}

/// Parses one bare or quoted key segment at the start of `text`.
fn take_key_segment(text: &str) -> Option<(KeySegment, &str)> {
    if text.starts_with('"') {
        let (name, rest) = take_string(text)?;
        return Some((KeySegment::quoted(name), rest));
    }
    let end = text.find(|c: char| !is_bare(c)).unwrap_or(text.len());
    let (name, rest) = text.split_at_checked(end)?;
    (!name.is_empty()).then(|| (KeySegment::bare(name), rest))
}

/// Parses a scalar or single-line array value at the start of `text`.
fn take_value(text: &str, depth: usize) -> Option<(TomlValue, &str)> {
    if text.starts_with('"') {
        let (string, rest) = take_string(text)?;
        return Some((TomlValue::Str(string), rest));
    }
    if text.starts_with('[') {
        return take_array(text, depth);
    }
    let end = text.find([' ', '\t', '#', ',', ']']).unwrap_or(text.len());
    let (token, rest) = text.split_at_checked(end)?;
    Some((parse_scalar(token)?, rest))
}

/// Parses a single-line `[v1, v2]` array at the start of `text`.
fn take_array(text: &str, depth: usize) -> Option<(TomlValue, &str)> {
    if depth >= MAX_ARRAY_DEPTH {
        return None;
    }
    let mut rest = text.strip_prefix('[')?.trim_start();
    let mut items = Vec::new();
    if let Some(after) = rest.strip_prefix(']') {
        return Some((TomlValue::Array(items), after));
    }
    loop {
        if items.len() >= MAX_ARRAY_ITEMS {
            return None;
        }
        let (value, tail) = take_value(rest, depth + 1)?;
        items.push(value);
        let tail = tail.trim_start();
        if let Some(after) = tail.strip_prefix(']') {
            return Some((TomlValue::Array(items), after));
        }
        let after_comma = tail.strip_prefix(',')?.trim_start();
        if let Some(after) = after_comma.strip_prefix(']') {
            return Some((TomlValue::Array(items), after));
        }
        rest = after_comma;
    }
}

/// Parses a boolean, signed integer or `f64` scalar token.
fn parse_scalar(token: &str) -> Option<TomlValue> {
    match token {
        "true" => return Some(TomlValue::Bool(true)),
        "false" => return Some(TomlValue::Bool(false)),
        _ => {}
    }
    if let Ok(int) = token.parse::<i64>() {
        return Some(TomlValue::Int(int));
    }
    let unsigned = token
        .strip_prefix('+')
        .or_else(|| token.strip_prefix('-'))
        .unwrap_or(token);
    let has_float_marker = unsigned.contains(['.', 'e', 'E']);
    let number = has_float_marker
        && unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    if number || matches!(unsigned, "inf" | "nan") {
        token.parse::<f64>().ok().map(TomlValue::F64)
    } else {
        None
    }
}

/// Parses a double-quoted string with TOML escapes at the start of `text`.
fn take_string(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    let mut string = String::new();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((string, text.get(at + 2..)?)),
            '\\' => string.push(unescape(&mut chars)?),
            c if c.is_control() && c != '\t' => return None,
            _ => string.push(c),
        }
    }
    None
}

/// Reads the character represented by an escape sequence after `\`.
fn unescape(chars: &mut core::str::CharIndices<'_>) -> Option<char> {
    let digits = match chars.next()?.1 {
        '"' => return Some('"'),
        '\\' => return Some('\\'),
        'n' => return Some('\n'),
        't' => return Some('\t'),
        'r' => return Some('\r'),
        'b' => return Some('\u{8}'),
        'f' => return Some('\u{c}'),
        'u' => 4,
        'U' => 8,
        _ => return None,
    };
    let mut code = 0_u32;
    for _ in 0..digits {
        code = code * 16 + chars.next()?.1.to_digit(16)?;
    }
    char::from_u32(code)
}

fn is_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

fn is_line_end(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with('#')
}

#[cfg(test)]
mod tests;
