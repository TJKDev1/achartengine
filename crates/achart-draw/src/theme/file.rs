//! Theme files: reading and writing the tokens of a [`Theme`] or a set of [`Overrides`].

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;
use alloc::string::String;
use core::fmt;

use super::value::{Hex, read_hex, read_oklch};
use super::{ColorToken, LengthToken, MotionToken, Overrides, Palette, Theme};
use crate::Color;

impl Theme {
    /// Reads a theme file.
    ///
    /// A theme file has one `name = value` per line, and is valid TOML, so editors highlight it:
    ///
    /// ```text
    /// # A dark theme with orange down candles.
    /// base = "dark"
    /// color.down = "#ff9800"
    /// color.up = "oklch(0.7 0.13 175)"
    /// width.line = 1.5
    /// motion.fast = 0
    /// ```
    ///
    /// `base` names the [`Palette`] and may come before or after the tokens; without it the theme
    /// starts from the default palette. Colours are `"#rrggbb"` or `"#rrggbbaa"` in quotes, or
    /// OKLCH as in CSS: `"oklch(L C H)"` or `"oklch(L C H / A)"`, with lightness and opacity from
    /// 0 to 1 and the hue in degrees. Lightness, chroma and opacity may be percentages, and any
    /// part may be `none`, which counts as 0. A colour outside sRGB loses chroma until it fits
    /// ([`Color::from_oklch`]). Lengths are a number of pixels, at least 0, and durations a whole number of milliseconds. A
    /// length of 0 hides what it sizes, such as text or a line. Blank lines and lines starting
    /// with `#` are skipped; a `#` after a value is part of the value, unlike in TOML. Each name
    /// may appear once.
    ///
    /// # Errors
    ///
    /// A [`FileError`] for the first line that isn't a known name with a valid value, or that
    /// repeats a name.
    pub fn parse(text: &str) -> Result<Self, FileError> {
        let mut palette = None;
        let mut overrides = Overrides::default();
        for (line, entry) in entries(text) {
            let at_line = |problem| FileError { line, problem };
            let (name, value) = entry.map_err(at_line)?;
            if name == "base" {
                if palette.is_some() {
                    return Err(at_line(Problem::Repeated(name.to_owned())));
                }
                palette = Some(read_palette(value).map_err(at_line)?);
            } else {
                read_token(&mut overrides, name, value).map_err(at_line)?;
            }
        }
        Ok(Self {
            palette: palette.unwrap_or_default(),
            overrides,
        })
    }
}

impl Overrides {
    /// Reads a file of overrides: a theme file, as [`Theme::parse`] describes, without `base`.
    /// A host keeps the overrides for one chart or panel this way.
    ///
    /// # Errors
    ///
    /// A [`FileError`] for the first line that isn't a known token with a valid value, that
    /// repeats a token, or that sets `base`.
    pub fn parse(text: &str) -> Result<Self, FileError> {
        let mut overrides = Self::default();
        for (line, entry) in entries(text) {
            let at_line = |problem| FileError { line, problem };
            let (name, value) = entry.map_err(at_line)?;
            read_token(&mut overrides, name, value).map_err(at_line)?;
        }
        Ok(overrides)
    }
}

/// Writes the theme as a file that [`Theme::parse`] reads back to the same theme.
impl fmt::Display for Theme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "base = \"{}\"", self.palette)?;
        write!(f, "{}", self.overrides)
    }
}

/// Writes the overrides as a file that [`Overrides::parse`] reads back to the same overrides.
impl fmt::Display for Overrides {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (token, color) in &self.colors {
            writeln!(f, "{} = \"{}\"", token.name(), Hex(*color))?;
        }
        // `f32`'s `Display` writes the shortest text that parses back to the same number.
        for (token, pixels) in &self.lengths {
            writeln!(f, "{} = {pixels}", token.name())?;
        }
        for (token, millis) in &self.motions {
            writeln!(f, "{} = {millis}", token.name())?;
        }
        Ok(())
    }
}

/// A line of a theme file that couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileError {
    /// The line, counting from 1.
    pub line: usize,
    /// What is wrong with it.
    pub problem: Problem,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.problem)
    }
}

impl core::error::Error for FileError {}

/// What is wrong with a line of a theme file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The line isn't a comment, blank, or `name = value`.
    NotAssignment,
    /// No token has this name.
    UnknownName(String),
    /// The name was set on an earlier line.
    Repeated(String),
    /// `base` in a file of overrides, which have no palette.
    BaseInOverrides,
    /// No palette has this name.
    UnknownPalette(String),
    /// The value of a colour token isn't `"#rrggbb"`, `"#rrggbbaa"`, `"oklch(L C H)"` or
    /// `"oklch(L C H / A)"`.
    BadColor(String),
    /// The value of a length token isn't a number of pixels, at least 0.
    BadLength(String),
    /// The value of a motion token isn't a whole number of milliseconds.
    BadMotion(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAssignment => f.write_str("expected `name = value`"),
            Self::UnknownName(name) => write!(f, "no token is called `{name}`"),
            Self::Repeated(name) => write!(f, "`{name}` is set twice"),
            Self::BaseInOverrides => f.write_str("overrides can't set `base`"),
            Self::UnknownPalette(name) => write!(f, "no palette is called `{name}`"),
            Self::BadColor(value) => {
                write!(f, "`{value}` isn't a colour such as \"#131722\"")
            }
            Self::BadLength(value) => {
                write!(f, "`{value}` isn't a number of pixels, at least 0")
            }
            Self::BadMotion(value) => {
                write!(f, "`{value}` isn't a whole number of milliseconds")
            }
        }
    }
}

/// Each line of `text` that sets something, with its number from 1, split into its name and
/// value.
fn entries(text: &str) -> impl Iterator<Item = (usize, Result<(&str, &str), Problem>)> {
    text.lines()
        .map(str::trim)
        .zip(1..)
        .filter(|(content, _)| !content.is_empty() && !content.starts_with('#'))
        .map(|(content, line)| {
            let entry = content
                .split_once('=')
                .map(|(name, value)| (name.trim(), value.trim()))
                .ok_or(Problem::NotAssignment);
            (line, entry)
        })
}

/// Sets the token `name` in `overrides` to `value`.
fn read_token(overrides: &mut Overrides, name: &str, value: &str) -> Result<(), Problem> {
    if name == "base" {
        return Err(Problem::BaseInOverrides);
    }
    if let Some(token) = ColorToken::from_name(name) {
        let color = read_color(value).ok_or_else(|| Problem::BadColor(value.to_owned()))?;
        return insert_new(&mut overrides.colors, token, color, name);
    }
    if let Some(token) = LengthToken::from_name(name) {
        let pixels = read_length(value).ok_or_else(|| Problem::BadLength(value.to_owned()))?;
        return insert_new(&mut overrides.lengths, token, pixels, name);
    }
    if let Some(token) = MotionToken::from_name(name) {
        let millis = read_motion(value).ok_or_else(|| Problem::BadMotion(value.to_owned()))?;
        return insert_new(&mut overrides.motions, token, millis, name);
    }
    Err(Problem::UnknownName(name.to_owned()))
}

/// Inserts `value` under `key`, unless `map` already has `key`, which the file set on an earlier
/// line as `name`.
fn insert_new<K: Ord, V>(
    map: &mut BTreeMap<K, V>,
    key: K,
    value: V,
    name: &str,
) -> Result<(), Problem> {
    match map.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(value);
            Ok(())
        }
        Entry::Occupied(_) => Err(Problem::Repeated(name.to_owned())),
    }
}

/// The palette named by `value`, a name in quotes such as `"dark"`.
fn read_palette(value: &str) -> Result<Palette, Problem> {
    unquote(value)
        .and_then(Palette::from_name)
        .ok_or_else(|| Problem::UnknownPalette(value.to_owned()))
}

/// The colour written in quotes as hex or as OKLCH.
fn read_color(value: &str) -> Option<Color> {
    let text = unquote(value)?;
    read_hex(text).or_else(|| read_oklch(text).map(Color::from_oklch))
}

/// A length of at least 0 pixels. `f32` parsing takes `inf` and `NaN` too, which aren't lengths.
fn read_length(value: &str) -> Option<f32> {
    let pixels: f32 = value.parse().ok()?;
    (pixels.is_finite() && pixels >= 0.0).then_some(pixels)
}

/// A whole number of milliseconds.
fn read_motion(value: &str) -> Option<u32> {
    value.parse().ok()
}

/// The text between the double quotes `value` starts and ends with.
fn unquote(value: &str) -> Option<&str> {
    value.strip_prefix('"')?.strip_suffix('"')
}
