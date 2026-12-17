//! RFC 8259 JSON parser.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Json, SyntaxError};

/// How deeply arrays and objects may nest when [`parse`] reads them. The limit keeps a hostile
/// input from overflowing the stack.
pub const MAX_DEPTH: usize = 64;

/// Parses `text`, which must hold one value and nothing after it but whitespace. A leading
/// byte-order mark is skipped, since some Windows editors add one when they save a file.
///
/// # Errors
///
/// A [`SyntaxError`] if `text` isn't valid JSON (RFC 8259), nests arrays or objects past
/// [`MAX_DEPTH`], repeats a member name in an object, or holds trailing non-whitespace bytes.
pub fn parse(text: &str) -> Result<Json, SyntaxError> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        at: 0,
    };
    if text.starts_with('\u{feff}') {
        parser.at = '\u{feff}'.len_utf8();
    }
    let value = parser.value(0)?;
    parser.skip_whitespace();
    if parser.at < parser.bytes.len() {
        return Err(parser.error("the end of the text"));
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn value(&mut self, depth: usize) -> Result<Json, SyntaxError> {
        if depth > MAX_DEPTH {
            return Err(self.error("arrays and objects nested at most 64 deep"));
        }
        self.skip_whitespace();
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Json::Str),
            Some(b't') => self.word("true", Json::Bool(true)),
            Some(b'f') => self.word("false", Json::Bool(false)),
            Some(b'n') => self.word("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error("a value")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, SyntaxError> {
        self.at += 1;
        let mut members: Vec<(String, Json)> = Vec::new();
        // A set, so an object with many members doesn't take quadratic time to check.
        let mut names = BTreeSet::new();
        self.skip_whitespace();
        if self.eat(b'}') {
            return Ok(Json::Object(members));
        }
        loop {
            self.skip_whitespace();
            let at = self.at;
            if self.peek() != Some(b'"') {
                return Err(self.error("a member's name"));
            }
            let name = self.string()?;
            if !names.insert(name.clone()) {
                return Err(SyntaxError {
                    at,
                    expected: "a name not used before in the object",
                });
            }
            self.skip_whitespace();
            if !self.eat(b':') {
                return Err(self.error("':'"));
            }
            let value = self.value(depth + 1)?;
            members.push((name, value));
            self.skip_whitespace();
            if self.eat(b'}') {
                return Ok(Json::Object(members));
            }
            if !self.eat(b',') {
                return Err(self.error("',' or '}'"));
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, SyntaxError> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.eat(b']') {
            return Ok(Json::Array(items));
        }
        // Each item takes at least one byte, so this bound is never reached; it keeps a bug in
        // the cursor from looping forever.
        for _ in 0..=self.bytes.len() {
            items.push(self.value(depth + 1)?);
            self.skip_whitespace();
            if self.eat(b']') {
                return Ok(Json::Array(items));
            }
            if !self.eat(b',') {
                return Err(self.error("',' or ']'"));
            }
        }
        Err(self.error("',' or ']'"))
    }

    /// Reads a string, from its opening quote.
    fn string(&mut self) -> Result<String, SyntaxError> {
        self.at += 1;
        let mut out = String::new();
        // Each round takes at least one byte, so this bound is never reached; it keeps a bug in
        // the cursor from looping forever.
        for _ in 0..=self.bytes.len() {
            let start = self.at;
            self.skip(|byte| byte != b'"' && byte != b'\\' && byte >= 0x20);
            // The text is a `str`, and the run stops only at ASCII bytes, so it is whole UTF-8.
            if let Some(run) = self
                .bytes
                .get(start..self.at)
                .and_then(|run| core::str::from_utf8(run).ok())
            {
                out.push_str(run);
            }
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    out.push(self.escape()?);
                }
                _ => return Err(self.error("'\"' to end the string")),
            }
        }
        Err(self.error("'\"' to end the string"))
    }

    /// Reads an escape, after its backslash.
    fn escape(&mut self) -> Result<char, SyntaxError> {
        let escaped = match self.peek() {
            Some(b'"') => '"',
            Some(b'\\') => '\\',
            Some(b'/') => '/',
            Some(b'b') => '\u{8}',
            Some(b'f') => '\u{c}',
            Some(b'n') => '\n',
            Some(b'r') => '\r',
            Some(b't') => '\t',
            Some(b'u') => {
                self.at += 1;
                return self.unicode_escape();
            }
            _ => return Err(self.error("an escape")),
        };
        self.at += 1;
        Ok(escaped)
    }

    /// Reads the digits of a `\u` escape, and of the low surrogate's escape after a high one.
    fn unicode_escape(&mut self) -> Result<char, SyntaxError> {
        let at = self.at;
        let unit = self.hex4()?;
        let code = if (0xd800..0xdc00).contains(&unit) {
            if !(self.eat(b'\\') && self.eat(b'u')) {
                return Err(self.error("a low surrogate's '\\u' escape"));
            }
            let low = self.hex4()?;
            if !(0xdc00..0xe000).contains(&low) {
                return Err(SyntaxError {
                    at,
                    expected: "a high surrogate followed by a low one",
                });
            }
            0x10000 + ((unit - 0xd800) << 10) + (low - 0xdc00)
        } else {
            unit
        };
        char::from_u32(code).ok_or(SyntaxError {
            at,
            expected: "a Unicode scalar value",
        })
    }

    fn hex4(&mut self) -> Result<u32, SyntaxError> {
        let mut value = 0;
        for _ in 0..4 {
            let digit = self
                .peek()
                .and_then(|byte| char::from(byte).to_digit(16))
                .ok_or_else(|| self.error("four hex digits"))?;
            value = value * 16 + digit;
            self.at += 1;
        }
        Ok(value)
    }

    /// Reads a number, checking it against JSON's grammar: `-`, an integer part without leading
    /// zeros, then an optional fraction and exponent.
    fn number(&mut self) -> Result<Json, SyntaxError> {
        let start = self.at;
        self.eat(b'-');
        if !self.eat(b'0') && self.digits() == 0 {
            return Err(self.error("a digit"));
        }
        if self.eat(b'.') && self.digits() == 0 {
            return Err(self.error("a digit after '.'"));
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if self.digits() == 0 {
                return Err(self.error("a digit in the exponent"));
            }
        }
        let text = self
            .bytes
            .get(start..self.at)
            .and_then(|text| core::str::from_utf8(text).ok())
            .unwrap_or_default();
        Ok(Json::Number(String::from(text)))
    }

    /// Skips a run of digits and returns its length.
    fn digits(&mut self) -> usize {
        self.skip(|byte| byte.is_ascii_digit())
    }

    /// Skips the bytes from here on that `keep` holds for, and returns how many there were.
    fn skip(&mut self, keep: impl Fn(u8) -> bool) -> usize {
        let count = self
            .bytes
            .get(self.at..)
            .unwrap_or_default()
            .iter()
            .take_while(|&&byte| keep(byte))
            .count();
        self.at += count;
        count
    }

    fn word(&mut self, word: &'static str, value: Json) -> Result<Json, SyntaxError> {
        if self
            .bytes
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(word.as_bytes()))
        {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.error(word))
        }
    }

    fn skip_whitespace(&mut self) {
        self.skip(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn error(&self, expected: &'static str) -> SyntaxError {
        SyntaxError {
            at: self.at,
            expected,
        }
    }
}
