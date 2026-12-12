//! Token values: literals, references to other tokens, `mix`, `alpha` and `*` (ADR 0060).

use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::{Color, Oklab, Oklch};

/// A token's value as a layer writes it: a literal, a reference to another token, a function of
/// other values, or several of these multiplied together.
///
/// ```text
/// value = term ("*" term)*
/// term  = number | colour | "{" token "}" | "below({" token "})" | function "(" value ("," value)* ")"
/// ```
///
/// A number is written as Rust and TOML write one, such as `2`, `-0.5` or `1e3`. A colour is hex,
/// `#rrggbb` or `#rrggbbaa`, or OKLCH as CSS writes it, such as `oklch(0.62 0.15 160 / 0.5)`.
/// `{color.up}` is the value of another token, and `below({color.up})` its value from the layers
/// under the one that wrote it. The functions are `mix(a, b, t)`, which blends colour `a` toward
/// `b` by `t` in OKLab, and `alpha(c, t)`, which multiplies a colour's opacity by `t`. Spaces may
/// go between the parts.
///
/// A value is at most [`Value::MAX_LENGTH`] bytes long, and its calls nest at most
/// [`Value::MAX_DEPTH`] deep.
///
/// A value only has to parse here. Whether the tokens it names exist, whether the kinds fit and
/// whether a function has the right number of values are checked when the theme resolves, since a
/// value may name a token of a plugin that isn't loaded yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    /// The value as written, which [`fmt::Display`] gives back, so a colour keeps the form it was
    /// written in.
    text: String,
    /// `text` parsed: terms to multiply, at least one.
    product: Vec<Term>,
}

impl Value {
    /// The longest value, in bytes. The base's values are under 60, and the limit keeps a value
    /// from a shared theme file quick to parse and evaluate.
    pub const MAX_LENGTH: usize = 1024;

    /// How deeply function calls may nest in a value. The base nests them 1 deep, and the limit
    /// keeps the parser's and the evaluator's recursion within a small stack: 2,000 nested calls
    /// would overflow a 1 MB stack.
    pub const MAX_DEPTH: usize = 32;

    /// Reads a value written as the type's docs describe. Spaces around it are dropped.
    ///
    /// # Errors
    ///
    /// A [`ValueError`] if `text` isn't a value.
    pub fn parse(text: &str) -> Result<Self, ValueError> {
        let text = text.trim();
        if text.len() > Self::MAX_LENGTH {
            return Err(ValueError::TooLong(text.len()));
        }
        let mut parser = Parser {
            text,
            at: 0,
            depth: 0,
        };
        let product = parser.product()?;
        if parser.at < text.len() {
            return Err(ValueError::Unexpected(parser.at));
        }
        Ok(Self {
            text: text.to_owned(),
            product,
        })
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// The colour, written as hex.
impl From<Color> for Value {
    fn from(color: Color) -> Self {
        Self {
            text: Hex(color).to_string(),
            product: vec![Term::Color(color.to_oklab())],
        }
    }
}

/// The number, written in decimal as `f64` displays it, which reads back as the same number.
impl TryFrom<f64> for Value {
    type Error = ValueError;

    /// # Errors
    ///
    /// [`ValueError::BadNumber`] for an infinity or NaN, which no value can write.
    fn try_from(number: f64) -> Result<Self, ValueError> {
        let text = number.to_string();
        if !number.is_finite() {
            return Err(ValueError::BadNumber(text));
        }
        Ok(Self {
            text,
            product: vec![Term::Number(number)],
        })
    }
}

/// Why some text isn't a [`Value`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValueError {
    /// The text ends where a value or a closing bracket should come.
    UnexpectedEnd,
    /// Something else stands at this byte, counting from 0.
    Unexpected(usize),
    /// A number that isn't one, or is too large to be finite.
    BadNumber(String),
    /// A colour that isn't `#rrggbb`, `#rrggbbaa` or `oklch(L C H)` with an optional `/ A`.
    BadColor(String),
    /// A reference with no name between its braces, or no closing brace.
    BadReference(String),
    /// Function calls nest more than [`Value::MAX_DEPTH`] deep.
    TooDeep,
    /// The value is longer than [`Value::MAX_LENGTH`] bytes; this many.
    TooLong(usize),
}

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd => f.write_str("the value ends early"),
            Self::Unexpected(at) => write!(f, "unexpected text at byte {}", at + 1),
            Self::BadNumber(text) => write!(f, "`{text}` isn't a number"),
            Self::BadColor(text) => write!(f, "`{text}` isn't a colour such as \"#131722\""),
            Self::BadReference(text) => {
                write!(f, "`{text}` isn't a reference such as {{color.up}}")
            }
            Self::TooDeep => write!(f, "functions nest more than {} deep", Value::MAX_DEPTH),
            Self::TooLong(length) => {
                write!(
                    f,
                    "the value is {length} bytes long, more than {}",
                    Value::MAX_LENGTH
                )
            }
        }
    }
}

impl core::error::Error for ValueError {}

/// One of the terms a [`Value`] multiplies.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Term {
    /// A number.
    Number(f64),
    /// A colour, brought into sRGB but not rounded to bytes.
    Color(Oklab),
    /// `{name}`: another token's value.
    Reference(String),
    /// `below({name})`: another token's value from the layers under this one.
    Below(String),
    /// `function(arguments)`, such as `mix`.
    Call {
        /// The function's name as written.
        function: String,
        /// Each argument: terms to multiply.
        arguments: Vec<Vec<Term>>,
    },
}

/// Reads a value from left to right. `at` is a byte offset into `text` that always lies on a
/// character boundary, since it only moves past characters it has read.
struct Parser<'a> {
    text: &'a str,
    at: usize,
    /// How many function calls the parser is inside.
    depth: usize,
}

impl<'a> Parser<'a> {
    /// `term ("*" term)*`.
    fn product(&mut self) -> Result<Vec<Term>, ValueError> {
        let mut terms = vec![self.term()?];
        while self.eat('*') {
            terms.push(self.term()?);
        }
        Ok(terms)
    }

    /// One term, after any spaces.
    fn term(&mut self) -> Result<Term, ValueError> {
        self.skip_spaces();
        match self.peek() {
            None => Err(ValueError::UnexpectedEnd),
            Some('{') => self.reference().map(Term::Reference),
            Some('#') => {
                let text = self.take_while(|c| c == '#' || c.is_ascii_alphanumeric());
                read_hex(text)
                    .map(|color| Term::Color(color.to_oklab()))
                    .ok_or_else(|| ValueError::BadColor(text.to_owned()))
            }
            Some(c) if c.is_ascii_digit() || matches!(c, '.' | '-' | '+') => self.number(),
            Some(c) if c.is_ascii_alphabetic() => self.call(),
            Some(_) => Err(ValueError::Unexpected(self.at)),
        }
    }

    /// `{name}`, with the name returned.
    fn reference(&mut self) -> Result<String, ValueError> {
        let start = self.at;
        self.at += 1;
        let name = self.take_while(|c| c != '}' && c != '{');
        let closed = self.peek() == Some('}');
        if closed {
            self.at += 1;
        }
        if !closed || name.is_empty() {
            let text = self.text.get(start..self.at).unwrap_or_default();
            return Err(ValueError::BadReference(text.to_owned()));
        }
        Ok(name.to_owned())
    }

    /// A number such as `2`, `-0.5` or `1e-3`.
    fn number(&mut self) -> Result<Term, ValueError> {
        let mut previous = None;
        let text = self.take_while(|c| {
            let sign = matches!(c, '+' | '-') && matches!(previous, None | Some('e' | 'E'));
            previous = Some(c);
            sign || c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E')
        });
        read_number(text)
            .map(Term::Number)
            .ok_or_else(|| ValueError::BadNumber(text.to_owned()))
    }

    /// A name followed by its arguments in brackets: `oklch(...)`, `below({name})` or a function
    /// call.
    fn call(&mut self) -> Result<Term, ValueError> {
        let start = self.at;
        let function = self.take_while(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        self.expect('(')?;
        if function.eq_ignore_ascii_case("oklch") {
            self.take_while(|c| c != ')');
            self.expect(')')?;
            let text = self.text.get(start..self.at).unwrap_or_default();
            return read_oklch(text)
                .map(|color| Term::Color(color.in_srgb()))
                .ok_or_else(|| ValueError::BadColor(text.to_owned()));
        }
        if function == "below" {
            self.skip_spaces();
            if self.peek() != Some('{') {
                return Err(self.unexpected());
            }
            let name = self.reference()?;
            self.expect(')')?;
            return Ok(Term::Below(name));
        }
        self.depth += 1;
        if self.depth > Value::MAX_DEPTH {
            return Err(ValueError::TooDeep);
        }
        let mut arguments = vec![self.product()?];
        while self.eat(',') {
            arguments.push(self.product()?);
        }
        self.expect(')')?;
        self.depth -= 1;
        Ok(Term::Call {
            function: function.to_owned(),
            arguments,
        })
    }

    /// Skips spaces, then reads `expected` or fails.
    fn expect(&mut self, expected: char) -> Result<(), ValueError> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    /// Skips spaces, then reads `expected` if it comes next.
    fn eat(&mut self, expected: char) -> bool {
        self.skip_spaces();
        let found = self.peek() == Some(expected);
        if found {
            self.at += expected.len_utf8();
        }
        found
    }

    /// The error for what stands at the current position.
    fn unexpected(&self) -> ValueError {
        match self.peek() {
            Some(_) => ValueError::Unexpected(self.at),
            None => ValueError::UnexpectedEnd,
        }
    }

    fn skip_spaces(&mut self) {
        self.take_while(char::is_whitespace);
    }

    /// Reads characters while `keep` says so, and returns them.
    fn take_while(&mut self, mut keep: impl FnMut(char) -> bool) -> &'a str {
        let rest = self.text.get(self.at..).unwrap_or_default();
        let length = rest.find(|c| !keep(c)).unwrap_or(rest.len());
        self.at += length;
        rest.get(..length).unwrap_or_default()
    }

    /// The next character.
    fn peek(&self) -> Option<char> {
        self.text.get(self.at..)?.chars().next()
    }
}

/// A finite number written as `f64` parses one, other than `inf` and `NaN`, which it takes too.
pub(super) fn read_number(text: &str) -> Option<f64> {
    let numeric = text
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'));
    let number: f64 = text.parse().ok()?;
    (numeric && number.is_finite()).then_some(number)
}

/// The colour written as `#rrggbb` or `#rrggbbaa`, in either case.
pub(super) fn read_hex(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?.as_bytes();
    let bytes: Vec<u8> = digits.chunks(2).map(hex_byte).collect::<Option<_>>()?;
    match *bytes.as_slice() {
        [r, g, b] => Some(Color::rgb(r, g, b)),
        [r, g, b, a] => Some(Color { r, g, b, a }),
        _ => None,
    }
}

/// The colour written as `oklch(L C H)` or `oklch(L C H / A)`, CSS's syntax without commas.
/// The name and the units may be in either case. Lightness, chroma and opacity may be
/// percentages, where 100% chroma is 0.4, the hue may end in `deg`, and any part may be `none`,
/// which counts as 0.
pub(super) fn read_oklch(text: &str) -> Option<Oklch> {
    let (name, rest) = text.split_once('(')?;
    let arguments = rest.strip_suffix(')')?;
    if !name.eq_ignore_ascii_case("oklch") {
        return None;
    }
    let (lch, alpha) = match arguments.split_once('/') {
        Some((lch, alpha)) => (lch, read_fraction(alpha.trim(), 1.0)?),
        None => (arguments, 1.0),
    };
    let mut parts = lch.split_whitespace();
    let (Some(lightness), Some(chroma), Some(hue), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    Some(Oklch {
        lightness: read_fraction(lightness, 1.0)?,
        // CSS counts 100% chroma as 0.4.
        chroma: read_fraction(chroma, 0.4)?,
        hue: read_hue(hue)?,
        alpha,
    })
}

/// A number, a percentage of `whole`, or `none`, which CSS counts as 0.
fn read_fraction(text: &str, whole: f64) -> Option<f64> {
    if text.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    match text.strip_suffix('%') {
        Some(percent) => Some(read_finite(percent)? / 100.0 * whole),
        None => read_finite(text),
    }
}

/// A hue in degrees, with or without `deg`, or `none`, which CSS counts as 0.
fn read_hue(text: &str) -> Option<f64> {
    if text.eq_ignore_ascii_case("none") {
        return Some(0.0);
    }
    let degrees = text
        .len()
        .checked_sub("deg".len())
        .and_then(|at| text.split_at_checked(at))
        .filter(|(_, unit)| unit.eq_ignore_ascii_case("deg"))
        .map_or(text, |(number, _)| number);
    read_finite(degrees)
}

/// A finite number. `f64` parsing takes `inf` and `NaN` too.
fn read_finite(text: &str) -> Option<f64> {
    text.parse().ok().filter(|number: &f64| number.is_finite())
}

/// The byte two hex digits stand for.
fn hex_byte(pair: &[u8]) -> Option<u8> {
    let [high, low] = pair else { return None };
    let digit = |byte: u8| char::from(byte).to_digit(16);
    u8::try_from(digit(*high)? * 16 + digit(*low)?).ok()
}

/// Writes a colour as `#rrggbb`, or `#rrggbbaa` when it isn't opaque.
pub(super) struct Hex(pub(super) Color);

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Color { r, g, b, a } = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")?;
        if a == u8::MAX {
            Ok(())
        } else {
            write!(f, "{a:02x}")
        }
    }
}

#[cfg(test)]
mod tests;
