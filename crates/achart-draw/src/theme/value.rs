//! Token values: literals, references to other tokens, `mix`, `alpha` and `*` (ADR 0060), and
//! the font lists and dash patterns of ADR 0061.

use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use super::{GenericFamily, Kind};
use crate::{Color, DashPattern, Oklab, Oklch};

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
/// under the one that wrote it. `{surface}` is the step of the ladder of surfaces the value is
/// drawn on, and `{surface+1}` to `{surface+4}` the steps above it (ADR 0061). The functions are
/// `mix(a, b, t)`, which blends colour `a` toward `b` by `t` in OKLab, or away from `b` when `t` is
/// below 0, and `alpha(c, t)`, which multiplies a colour's opacity by `t`. Spaces may go between the parts.
///
/// A value is at most [`Value::MAX_LENGTH`] bytes long, and its calls nest at most
/// [`Value::MAX_DEPTH`] deep.
///
/// Fonts and dashes have forms of their own, which [`Value::parse_for`] reads.
///
/// A value only has to parse here. Whether the tokens it names exist, whether the kinds fit and
/// whether a function has the right number of values are checked when the theme resolves, since a
/// value may name a token of a plugin that isn't loaded yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    /// The value as written, which [`fmt::Display`] gives back, so a colour keeps the form it was
    /// written in.
    text: String,
    /// `text` parsed.
    form: Form,
}

/// A [`Value`] parsed.
#[derive(Clone, Debug, PartialEq)]
enum Form {
    /// Terms to multiply, at least one.
    Product(Vec<Term>),
    /// A font's families and the fonts spliced in, in order, at least one.
    Font(Vec<FontPart>),
    /// A dash's lengths, which the resolver checks, or none for a solid line.
    Dash(Vec<f64>),
}

/// One part of a font list.
#[derive(Clone, Debug, PartialEq)]
enum FontPart {
    /// A family's name, such as `Inter` or the generic `ui`.
    Family(String),
    /// `{name}` or `below({name})`: another font's families.
    Font(Term),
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
        Ok(Self {
            text: text.to_owned(),
            form: Form::Product(parse_product(text)?),
        })
    }

    /// Reads a value for a token of `kind`, as a theme file does. A font and a dash have forms of
    /// their own, which the other kinds read as [`Value::parse`] does:
    ///
    /// ```text
    /// font = part ("," part)*
    /// part = family | "{" token "}" | "below({" token "})"
    /// dash = "none" | number (" " number)* | "{" token "}" | "below({" token "})"
    /// ```
    ///
    /// A family is a name such as `Inter` or `Source Serif 4`, or one of the generic families
    /// `ui`, `mono` and `serif`, and `{font.ui}` splices in another font's families. A dash lists
    /// the lengths a line draws and skips, in multiples of its width; whether they make a
    /// [`DashPattern`] is checked when the theme resolves.
    ///
    /// # Errors
    ///
    /// A [`ValueError`] if `text` isn't a value of that form.
    pub fn parse_for(kind: Kind, text: &str) -> Result<Self, ValueError> {
        let text = text.trim();
        let form = match kind {
            Kind::Font => parse_font(text)?,
            Kind::Dash => parse_dash(text)?,
            Kind::Color | Kind::Length | Kind::Duration | Kind::Number | Kind::Weight => {
                Form::Product(parse_product(text)?)
            }
        };
        Ok(Self {
            text: text.to_owned(),
            form,
        })
    }
}

/// `text`, trimmed, as terms to multiply.
fn parse_product(text: &str) -> Result<Vec<Term>, ValueError> {
    check_length(text)?;
    let mut parser = Parser::new(text);
    let product = parser.product()?;
    if parser.at < text.len() {
        return Err(ValueError::Unexpected(parser.at));
    }
    Ok(product)
}

/// `text`, trimmed, as a font list.
fn parse_font(text: &str) -> Result<Form, ValueError> {
    check_length(text)?;
    let mut parts = Vec::new();
    let mut start = 0;
    for written in text.split(',') {
        let at = start + (written.len() - written.trim_start().len());
        start += written.len() + ','.len_utf8();
        parts.push(font_part(text, written.trim(), at)?);
    }
    Ok(Form::Font(parts))
}

/// The part of a font list `written` at byte `at` of `text`.
fn font_part(text: &str, written: &str, at: usize) -> Result<FontPart, ValueError> {
    let bad = || ValueError::BadFamily(written.to_owned());
    if written.starts_with('{') || written.contains('(') {
        let mut parser = Parser {
            at,
            ..Parser::new(text)
        };
        let term = parser.term()?;
        parser.skip_spaces();
        if parser.at < at + written.len() {
            return Err(ValueError::Unexpected(parser.at));
        }
        return match term {
            Term::Reference(_) | Term::Below(_) => Ok(FontPart::Font(term)),
            Term::Number(_) | Term::Color(_) | Term::Call { .. } => Err(bad()),
        };
    }
    let forbidden = |c: char| c.is_control() || matches!(c, '{' | '}' | ')' | '"' | '\'');
    if written.is_empty() || written.contains(forbidden) {
        return Err(bad());
    }
    Ok(FontPart::Family(written.to_owned()))
}

/// `text`, trimmed, as a dash.
fn parse_dash(text: &str) -> Result<Form, ValueError> {
    if text == "none" {
        return Ok(Form::Dash(Vec::new()));
    }
    if text.starts_with('{') || text.contains('(') {
        return parse_product(text).map(Form::Product);
    }
    check_length(text)?;
    if text.is_empty() {
        return Err(ValueError::UnexpectedEnd);
    }
    let mut lengths = Vec::new();
    for piece in text.split_whitespace() {
        let Some(number) = read_number(piece) else {
            return Err(ValueError::BadDash(text.to_owned()));
        };
        lengths.push(number);
    }
    Ok(Form::Dash(lengths))
}

/// Refuses a value longer than [`Value::MAX_LENGTH`].
const fn check_length(text: &str) -> Result<(), ValueError> {
    if text.len() > Value::MAX_LENGTH {
        return Err(ValueError::TooLong(text.len()));
    }
    Ok(())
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
            form: Form::Product(vec![Term::Color(color.to_oklab())]),
        }
    }
}

impl Value {
    /// The number 0, which [`Theme::source`](super::Theme::source) gives if a base value
    /// didn't parse. The tests check that every base value parses.
    pub(super) fn zero() -> Self {
        Self {
            text: "0".to_owned(),
            form: Form::Product(vec![Term::Number(0.0)]),
        }
    }

    /// The names of the tokens the value refers to, with or without `below`, in the order they're
    /// written.
    pub(super) fn names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        match &self.form {
            Form::Product(terms) => names_in(terms, &mut names),
            Form::Font(parts) => {
                for part in parts {
                    if let FontPart::Font(term) = part {
                        names_in(core::slice::from_ref(term), &mut names);
                    }
                }
            }
            Form::Dash(_) => {}
        }
        names
    }
}

/// Adds the names of the tokens `terms` refer to onto `names`.
fn names_in<'a>(terms: &'a [Term], names: &mut Vec<&'a str>) {
    for term in terms {
        match term {
            Term::Reference(name) | Term::Below(name) => names.push(name),
            Term::Call { arguments, .. } => {
                for argument in arguments {
                    names_in(argument, names);
                }
            }
            Term::Number(_) | Term::Color(_) => {}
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
            form: Form::Product(vec![Term::Number(number)]),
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
    /// A font's family that is empty or holds a character a name can't, such as `{` or `"`.
    BadFamily(String),
    /// A dash that isn't `none` or lengths separated by spaces.
    BadDash(String),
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
            Self::BadFamily(text) => {
                write!(f, "`{text}` isn't a font family such as Inter or ui")
            }
            Self::BadDash(text) => {
                write!(f, "`{text}` isn't a dash such as \"4 3\" or \"none\"")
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
    const fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            depth: 0,
        }
    }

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
    float::parse_finite_f64(text)
}

/// Parses a literal colour written as `#rrggbb`, `#rrggbbaa` or CSS `oklch(...)`.
pub(crate) fn parse_color(text: &str) -> Option<Color> {
    if text.starts_with('#') {
        read_hex(text)
    } else {
        read_oklch(text).map(Color::from_oklch)
    }
}

/// The colour written as `#rrggbb` or `#rrggbbaa`, in either case.
fn read_hex(text: &str) -> Option<Color> {
    let digits = text.strip_prefix('#')?.as_bytes();
    match digits {
        [r0, r1, g0, g1, b0, b1] => Some(Color::rgb(
            hex_byte(&[*r0, *r1])?,
            hex_byte(&[*g0, *g1])?,
            hex_byte(&[*b0, *b1])?,
        )),
        [r0, r1, g0, g1, b0, b1, a0, a1] => Some(Color {
            r: hex_byte(&[*r0, *r1])?,
            g: hex_byte(&[*g0, *g1])?,
            b: hex_byte(&[*b0, *b1])?,
            a: hex_byte(&[*a0, *a1])?,
        }),
        _ => None,
    }
}

/// The colour written as `oklch(L C H)` or `oklch(L C H / A)`, CSS's syntax without commas.
/// The name and the units may be in either case. Lightness, chroma and opacity may be
/// percentages, where 100% chroma is 0.4, the hue may end in `deg`, and any part may be `none`,
/// which counts as 0.
fn read_oklch(text: &str) -> Option<Oklch> {
    let (name, rest) = text.split_once('(')?;
    let arguments = rest.strip_suffix(')')?;
    if !name.eq_ignore_ascii_case("oklch") {
        return None;
    }
    let (lch, alpha) = match arguments.split_once('/') {
        Some((lch, alpha)) => (lch, read_fraction(alpha.trim_ascii(), 1.0)?),
        None => (arguments, 1.0),
    };
    let mut parts = lch.split_ascii_whitespace();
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
    float::parse_finite_f64(text)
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

/// What a value evaluates to before the resolver checks it against its token's kind.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Operand {
    /// A plain number.
    Number(f64),
    /// A length in pixels.
    Length(f64),
    /// A duration in milliseconds.
    Duration(f64),
    /// A colour, kept in OKLab so that nothing rounds until the end.
    Color(Oklab),
    /// A text weight.
    Weight(f64),
    /// A font's families, ending in a generic one.
    Font(Vec<String>),
    /// A dash pattern.
    Dash(DashPattern),
}

/// Why a value has no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Failure<E> {
    /// It names a token that doesn't exist.
    UnknownToken(String),
    /// A part has the wrong kind, such as a colour times a number.
    WrongKind,
    /// It calls a function that doesn't exist, or with the wrong number of values.
    BadCall(String),
    /// Looking a token up failed in a way the resolver handles, such as a cycle.
    Lookup(E),
}

/// How a value finds the tokens it refers to.
pub(super) trait Lookup {
    /// What a lookup can fail with besides the failures of a value.
    type Error;

    /// The value of the token called `name`, from the whole stack if `below` is false, or from
    /// the layers under the value's own if it is true.
    fn token(&mut self, name: &str, below: bool) -> Result<Operand, Failure<Self::Error>>;
}

impl Value {
    /// What the value comes to, with each token it names looked up in `lookup`. The result may
    /// not be finite; the resolver checks.
    pub(super) fn evaluate<L: Lookup>(&self, lookup: &mut L) -> Result<Operand, Failure<L::Error>> {
        match &self.form {
            Form::Product(terms) => evaluate_product(terms, lookup),
            Form::Font(parts) => evaluate_font(parts, lookup),
            Form::Dash(lengths) => dash(lengths).ok_or(Failure::WrongKind),
        }
    }
}

/// The terms multiplied together. A number times a number is a number, and a length, a duration
/// or a weight times a number keeps its kind; anything else is the wrong kind.
fn evaluate_product<L: Lookup>(
    terms: &[Term],
    lookup: &mut L,
) -> Result<Operand, Failure<L::Error>> {
    let mut terms = terms.iter();
    let first = terms.next().ok_or(Failure::WrongKind)?;
    let mut product = evaluate_term(first, lookup)?;
    for term in terms {
        product = multiply(product, evaluate_term(term, lookup)?).ok_or(Failure::WrongKind)?;
    }
    Ok(product)
}

/// `a` times `b`, if one of them is a number.
fn multiply(a: Operand, b: Operand) -> Option<Operand> {
    let (by, operand) = match (a, b) {
        (Operand::Number(by), operand) | (operand, Operand::Number(by)) => (by, operand),
        (
            Operand::Length(_)
            | Operand::Duration(_)
            | Operand::Color(_)
            | Operand::Weight(_)
            | Operand::Font(_)
            | Operand::Dash(_),
            Operand::Length(_)
            | Operand::Duration(_)
            | Operand::Color(_)
            | Operand::Weight(_)
            | Operand::Font(_)
            | Operand::Dash(_),
        ) => return None,
    };
    match operand {
        Operand::Number(x) => Some(Operand::Number(x * by)),
        Operand::Length(x) => Some(Operand::Length(x * by)),
        Operand::Duration(x) => Some(Operand::Duration(x * by)),
        Operand::Weight(x) => Some(Operand::Weight(x * by)),
        Operand::Color(_) | Operand::Font(_) | Operand::Dash(_) => None,
    }
}

/// The families of a font list, with the fonts it splices in looked up. A family listed twice
/// keeps its first place, and a list that doesn't end in a generic family gets `ui` at the end.
fn evaluate_font<L: Lookup>(
    parts: &[FontPart],
    lookup: &mut L,
) -> Result<Operand, Failure<L::Error>> {
    let mut families: Vec<String> = Vec::new();
    for part in parts {
        let spliced = match part {
            FontPart::Family(family) => vec![family.clone()],
            FontPart::Font(term) => match evaluate_term(term, lookup)? {
                Operand::Font(families) => families,
                Operand::Number(_)
                | Operand::Length(_)
                | Operand::Duration(_)
                | Operand::Color(_)
                | Operand::Weight(_)
                | Operand::Dash(_) => return Err(Failure::WrongKind),
            },
        };
        for family in spliced {
            if !families
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(&family))
            {
                families.push(family);
            }
        }
    }
    let ends_generic = families
        .last()
        .is_some_and(|family| GenericFamily::from_name(family).is_some());
    if !ends_generic {
        let ui = GenericFamily::Ui.name();
        families.retain(|family| family != ui);
        families.push(ui.to_owned());
    }
    Ok(Operand::Font(families))
}

/// The dash that draws and skips `lengths`, if they make one.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a length too large for f32 becomes infinite, which DashPattern refuses"
)]
fn dash(lengths: &[f64]) -> Option<Operand> {
    let lengths: Vec<f32> = lengths.iter().map(|&length| length as f32).collect();
    DashPattern::new(&lengths).map(Operand::Dash)
}

fn evaluate_term<L: Lookup>(term: &Term, lookup: &mut L) -> Result<Operand, Failure<L::Error>> {
    match term {
        Term::Number(number) => Ok(Operand::Number(*number)),
        Term::Color(color) => Ok(Operand::Color(*color)),
        Term::Reference(name) => lookup.token(name, false),
        Term::Below(name) => lookup.token(name, true),
        Term::Call {
            function,
            arguments,
        } => {
            let mut values = Vec::with_capacity(arguments.len());
            for argument in arguments {
                values.push(evaluate_product(argument, lookup)?);
            }
            call(function, &values)
        }
    }
}

/// `function` applied to `values`.
fn call<E>(function: &str, values: &[Operand]) -> Result<Operand, Failure<E>> {
    match (function, values) {
        ("mix", [a, b, t]) => Ok(Operand::Color(mix(color(a)?, color(b)?, number(t)?))),
        ("alpha", [c, t]) => {
            let c = color(c)?;
            Ok(Operand::Color(Oklab {
                alpha: c.alpha * unit(number(t)?),
                ..c
            }))
        }
        _ => Err(Failure::BadCall(function.to_owned())),
    }
}

/// `a` blended toward `b` by `t`, which is clamped to -1 to 1, in OKLab with premultiplied
/// opacity, as CSS's `color-mix` blends. Without the premultiplying, a see-through black end
/// would pull the colour toward black.
///
/// Below 0, `a` moves away from `b`, which can lead out of sRGB. That result is cut off at the
/// nearest channels sRGB has, so a value mixed from it starts at the colour that is drawn.
pub(super) fn mix(a: Oklab, b: Oklab, t: f64) -> Oklab {
    if t < 0.0 {
        return Color::from_oklab(blend(a, b, t.max(-1.0))).to_oklab();
    }
    blend(a, b, unit(t))
}

fn blend(a: Oklab, b: Oklab, t: f64) -> Oklab {
    let between = |x: f64, y: f64| x + (y - x) * t;
    let alpha = between(a.alpha, b.alpha);
    if alpha <= 0.0 {
        // Both ends are invisible, so there is nothing to weigh the colours by.
        return Oklab {
            lightness: between(a.lightness, b.lightness),
            a: between(a.a, b.a),
            b: between(a.b, b.b),
            alpha,
        };
    }
    let premultiplied = |x: f64, y: f64| between(x * a.alpha, y * b.alpha) / alpha;
    Oklab {
        lightness: premultiplied(a.lightness, b.lightness),
        a: premultiplied(a.a, b.a),
        b: premultiplied(a.b, b.b),
        alpha,
    }
}

/// `t` clamped to 0 to 1. A NaN stays NaN, which the resolver drops as not finite.
fn unit(t: f64) -> f64 {
    if t.is_nan() { t } else { t.max(0.0).min(1.0) }
}

fn color<E>(operand: &Operand) -> Result<Oklab, Failure<E>> {
    match operand {
        Operand::Color(color) => Ok(*color),
        Operand::Number(_)
        | Operand::Length(_)
        | Operand::Duration(_)
        | Operand::Weight(_)
        | Operand::Font(_)
        | Operand::Dash(_) => Err(Failure::WrongKind),
    }
}

fn number<E>(operand: &Operand) -> Result<f64, Failure<E>> {
    match operand {
        Operand::Number(number) => Ok(*number),
        Operand::Color(_)
        | Operand::Length(_)
        | Operand::Duration(_)
        | Operand::Weight(_)
        | Operand::Font(_)
        | Operand::Dash(_) => Err(Failure::WrongKind),
    }
}

mod float;

#[cfg(test)]
mod tests;
