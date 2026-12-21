//! Theme files: a layer's values, the theme it builds on and the modes it has, as text.

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
use alloc::collections::btree_map::Entry;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use super::value::read_number;
use super::{BuiltIn, Layer, Mode, Theme, Token, Value, ValueError};

/// A theme file: a [`Layer`], the theme it builds on and the modes it has.
///
/// A theme file has one `name = value` per line, and is valid TOML, so editors highlight it.
/// Lines before any section apply to both modes, and `[light]` and `[dark]` sections hold values
/// for one mode, which may set a name the first part already set:
///
/// ```text
/// # Stone: warm greys, rounder panels.
/// base = "default"
/// about.name = "Stone"
/// about.license = "CC0-1.0"
/// knob.roundness = 1.25
/// color.handle-fill = "{color.surface-1}"
///
/// [light]
/// knob.canvas = "#f5f2ec"
/// knob.ink = "#2a2620"
///
/// [dark]
/// knob.canvas = "#1d1b18"
/// knob.ink = "#ede7dc"
/// ```
///
/// A value is a number, or any [`Value`] in quotes, such as a colour or `"2 * {knob.weight}"`.
/// Blank lines and lines starting with `#` are skipped, and as in TOML a `#` after a closing quote,
/// a number or a section's `]` starts a comment. A name that isn't a token, such as a typo or a
/// token from a newer engine, is skipped and kept in [`Layer::skipped`], so a theme written for a
/// newer app still loads. A token's old name reads as its new one, and is kept in
/// [`Layer::renamed`], whether it names the token set or one a value refers to.
///
/// A quoted key such as `"plugin/achart.rsi/overbought"` sets a plugin token. The layer
/// keeps these overrides even when no loaded plugin declares them.
///
/// The `about.` names say who made the theme ([`About`]). They go before the first section with
/// `base` and `modes`, and an `about.` name that isn't one of the five is skipped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeFile {
    /// `base`: the name of the theme this one builds on, which lies under it. A [`BuiltIn`]
    /// name or a theme file the host finds. Without it the theme builds on `default`.
    pub base: Option<String>,
    /// `modes`: the modes the theme has, or `None` for its base's.
    pub modes: Option<Modes>,
    /// The values.
    pub layer: Layer,
}

impl ThemeFile {
    /// The longest file [`ThemeFile::parse`] reads, in bytes: 64 KiB, about a hundred times the
    /// size of a theme that sets every token in both modes.
    pub const MAX_SIZE: usize = 64 * 1024;

    /// The most skipped, renamed or unused names reported per category per layer. A file can
    /// repeat a name or list many, and a list of warnings that long helps nobody.
    pub const MAX_NOTED: usize = 100;

    /// Reads a theme file into a layer called `name`.
    ///
    /// # Errors
    ///
    /// A [`FileError`] for a file longer than [`ThemeFile::MAX_SIZE`], or for the first line
    /// that isn't a comment, a section or `name = value` with a valid value, or that sets a name
    /// its section already set.
    pub fn parse(name: &str, text: &str) -> Result<Self, FileError> {
        if text.len() > Self::MAX_SIZE {
            return Err(FileError {
                line: 0,
                problem: Problem::TooLarge(text.len()),
            });
        }
        let mut file = Self {
            layer: Layer::new(name),
            ..Self::default()
        };
        let mut section = None;
        // A list, since it holds at most the two modes. A `BTreeSet<Mode>` would add 4 KB of
        // B-tree code to the web build (#527).
        let mut sections_seen = Vec::new();
        for (line, content) in lines(text) {
            let at_line = |problem| FileError { line, problem };
            if let Some(header) = content.strip_prefix('[') {
                let mode = read_section(header).map_err(at_line)?;
                if sections_seen.contains(&mode) {
                    return Err(at_line(Problem::Repeated(content.to_owned())));
                }
                sections_seen.push(mode);
                section = Some(mode);
                continue;
            }
            file.read_line(section, content).map_err(at_line)?;
        }
        Ok(file)
    }

    /// The theme on a built-in base, in `mode` unless the file or its base has only one mode.
    /// `None` if `base` names a theme file, which the host loads.
    #[must_use]
    pub fn theme(&self, mode: Mode) -> Option<Theme> {
        let base = match &self.base {
            Some(name) => BuiltIn::from_name(name)?,
            None => BuiltIn::Default,
        };
        let mode = match self.modes {
            Some(Modes::Light) => Mode::Light,
            Some(Modes::Dark) => Mode::Dark,
            Some(Modes::Both) => mode,
            None => base.only_mode().unwrap_or(mode),
        };
        let mut layers = base.layers();
        layers.push(self.layer.clone());
        Some(Theme::from_layers(mode, layers))
    }

    /// Reads one `name = value` line in `section`, `None` for the part before any section.
    fn read_line(&mut self, section: Option<Mode>, content: &str) -> Result<(), Problem> {
        let (name, value) = content
            .split_once('=')
            .map(|(name, value)| (name.trim(), strip_comment(value.trim())))
            .ok_or(Problem::NotAssignment)?;
        if let Some(name) = unquote(name).filter(|name| super::is_plugin_token(name)) {
            let value = read_value(None, value)?;
            self.layer.note_old_references(&value);
            if self
                .layer
                .plugin_values
                .insert((name.to_owned(), section), value)
                .is_some()
            {
                return Err(Problem::Repeated(name.to_owned()));
            }
            return Ok(());
        }
        let name = unquote(name).unwrap_or(name);
        if let Some(field) = name.strip_prefix("about.") {
            if section.is_some() {
                return Err(Problem::InSection(name.to_owned()));
            }
            let Some(slot) = self.layer.about.field(field) else {
                self.layer.skip(name);
                return Ok(());
            };
            let text = unquote(value).ok_or_else(|| Problem::NeedsQuotes(value.to_owned()))?;
            return set_once(slot, text.to_owned(), name);
        }
        match (name, section) {
            ("base" | "modes", Some(_)) => Err(Problem::InSection(name.to_owned())),
            ("base", None) => {
                let base = unquote(value).ok_or_else(|| Problem::BadBase(value.to_owned()))?;
                set_once(&mut self.base, base.to_owned(), name)
            }
            ("modes", None) => {
                let modes = unquote(value)
                    .and_then(Modes::from_name)
                    .ok_or_else(|| Problem::BadModes(value.to_owned()))?;
                set_once(&mut self.modes, modes, name)
            }
            _ => self.read_token(section, name, value),
        }
    }

    /// Sets the token called `name` to `value` in `section`, or skips the name if no token has
    /// it.
    fn read_token(
        &mut self,
        section: Option<Mode>,
        name: &str,
        value: &str,
    ) -> Result<(), Problem> {
        let Some(token) = self.layer.read_name(name) else {
            self.layer.skip(name);
            return Ok(());
        };
        let value = read_value(Some(token), value)?;
        self.layer.note_old_references(&value);
        let values = match section {
            None => &mut self.layer.values,
            Some(Mode::Light) => &mut self.layer.light,
            Some(Mode::Dark) => &mut self.layer.dark,
        };
        insert_new(values, token, value, name)
    }
}

/// Writes the file so that [`ThemeFile::parse`] reads it back the same, apart from the names in
/// [`Layer::skipped`], which have no value to write.
impl fmt::Display for ThemeFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(base) = &self.base {
            writeln!(f, "base = \"{base}\"")?;
        }
        if let Some(modes) = self.modes {
            writeln!(f, "modes = \"{}\"", modes.name())?;
        }
        for (field, text) in self.layer.about.fields() {
            if let Some(text) = text {
                writeln!(f, "about.{field} = \"{text}\"")?;
            }
        }
        write_values(f, &self.layer.values)?;
        write_plugins(f, &self.layer, None)?;
        for mode in Mode::ALL {
            let values = self.layer.for_mode(mode);
            if !values.is_empty()
                || self
                    .layer
                    .plugin_values
                    .iter()
                    .any(|((_, section), _)| *section == Some(mode))
            {
                writeln!(f, "\n[{mode}]")?;
                write_values(f, values)?;
                write_plugins(f, &self.layer, Some(mode))?;
            }
        }
        Ok(())
    }
}

/// Who made a theme and what it is, from its file's `about.` names (ADR 0061). A theme picker
/// or a gallery shows them; they change nothing about how the theme draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    /// `about.name`, such as "Stone".
    pub name: Option<String>,
    /// `about.author`.
    pub author: Option<String>,
    /// `about.version`, such as "1.2".
    pub version: Option<String>,
    /// `about.description`.
    pub description: Option<String>,
    /// `about.license`, an SPDX expression such as "CC0-1.0".
    pub license: Option<String>,
}

impl About {
    /// Whether it says nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fields().iter().all(|(_, text)| text.is_none())
    }

    /// Each field by its name after `about.`, in the order a theme file writes them.
    fn fields(&self) -> [(&'static str, Option<&str>); 5] {
        [
            ("name", self.name.as_deref()),
            ("author", self.author.as_deref()),
            ("version", self.version.as_deref()),
            ("description", self.description.as_deref()),
            ("license", self.license.as_deref()),
        ]
    }

    /// The field called `about.{name}`, if there is one.
    fn field(&mut self, name: &str) -> Option<&mut Option<String>> {
        match name {
            "name" => Some(&mut self.name),
            "author" => Some(&mut self.author),
            "version" => Some(&mut self.version),
            "description" => Some(&mut self.description),
            "license" => Some(&mut self.license),
            _ => None,
        }
    }
}

/// The modes a theme has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Modes {
    /// Light mode only. The host shows the theme in light mode whatever the user picked.
    Light,
    /// Dark mode only, such as a low-light theme.
    Dark,
    /// Both, so the user picks.
    Both,
}

impl Modes {
    /// Every choice.
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::Both];

    /// The value of `modes` in theme files: `light`, `dark`, or `light dark` as in CSS's
    /// `color-scheme`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Both => "light dark",
        }
    }

    /// The modes called `name`, if `name` is one of [`Modes::name`]'s.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|modes| modes.name() == name)
    }
}

/// A line of a theme file that couldn't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileError {
    /// The line, counting from 1, or 0 for a problem with the whole file.
    pub line: usize,
    /// What is wrong with it.
    pub problem: Problem,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            0 => write!(f, "{}", self.problem),
            line => write!(f, "line {line}: {}", self.problem),
        }
    }
}

impl core::error::Error for FileError {}

/// What is wrong with a line of a theme file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The line isn't a comment, blank, a section or `name = value`.
    NotAssignment,
    /// A section other than `[light]` and `[dark]`.
    UnknownSection(String),
    /// The name, or the section, was set earlier in the same section.
    Repeated(String),
    /// `base` or `modes` inside a section; they go before the first.
    InSection(String),
    /// `base` isn't a name in quotes.
    BadBase(String),
    /// `modes` isn't `"light"`, `"dark"` or `"light dark"`.
    BadModes(String),
    /// A value without quotes that isn't a number.
    NeedsQuotes(String),
    /// A value in quotes that isn't a [`Value`].
    BadValue(String, ValueError),
    /// The file is longer than [`ThemeFile::MAX_SIZE`]; this many bytes.
    TooLarge(usize),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAssignment => f.write_str("expected `name = value`"),
            Self::UnknownSection(header) => {
                write!(f, "`{header}` isn't a section; they are [light] and [dark]")
            }
            Self::Repeated(name) => write!(f, "`{name}` is set twice"),
            Self::InSection(name) => write!(f, "`{name}` goes before the first section"),
            Self::BadBase(value) => write!(f, "`{value}` isn't a theme name in quotes"),
            Self::BadModes(value) => {
                write!(f, "`{value}` isn't \"light\", \"dark\" or \"light dark\"")
            }
            Self::NeedsQuotes(value) => write!(f, "`{value}` needs quotes"),
            Self::BadValue(value, error) => write!(f, "`{value}`: {error}"),
            Self::TooLarge(size) => write!(
                f,
                "the file is {size} bytes long, more than {}",
                ThemeFile::MAX_SIZE
            ),
        }
    }
}

/// Each line of `text` that holds something, with its number from 1.
fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .map(str::trim)
        .zip(1..)
        .filter(|(content, _)| !content.is_empty() && !content.starts_with('#'))
        .map(|(content, line)| (line, content))
}

/// The mode of a section header, `header` being the text after its `[`.
fn read_section(header: &str) -> Result<Mode, Problem> {
    let unknown = || Problem::UnknownSection(alloc::format!("[{header}"));
    let name = header
        .split_once(']')
        .filter(|(_, rest)| is_comment(rest))
        .map(|(name, _)| name.trim());
    match name {
        Some("light") => Ok(Mode::Light),
        Some("dark") => Ok(Mode::Dark),
        Some(_) | None => Err(unknown()),
    }
}

/// `value` without the comment after it, if it has one: a `#` after its closing quote, or after a
/// value without quotes, such as a number. A `#` that starts the value is left, so a colour without
/// quotes is reported as needing them.
fn strip_comment(value: &str) -> &str {
    let end = match value.strip_prefix('"') {
        Some(quoted) => quoted.find('"').map(|at| at + 2),
        None => value.find('#').filter(|&at| at > 0),
    };
    match end.and_then(|end| value.split_at_checked(end)) {
        Some((value, rest)) if is_comment(rest) => value.trim_end(),
        Some(_) | None => value,
    }
}

/// Whether `rest`, what follows a value or a section's `]`, is blank or a comment.
fn is_comment(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

/// A value for `token`: a number as it stands, or a [`Value`] in quotes, read by the token's kind.
fn read_value(token: Option<Token>, text: &str) -> Result<Value, Problem> {
    let quoted = unquote(text);
    if quoted.is_none() && read_number(text).is_none() {
        return Err(Problem::NeedsQuotes(text.to_owned()));
    }
    let body = quoted.unwrap_or(text);
    match token {
        Some(token) => Value::parse_for(token.kind(), body),
        None => Value::parse(body),
    }
    .map_err(|error| Problem::BadValue(text.to_owned(), error))
}

/// Sets `slot` to `value`, unless the file set it earlier as `name`.
fn set_once<T>(slot: &mut Option<T>, value: T, name: &str) -> Result<(), Problem> {
    if slot.is_some() {
        return Err(Problem::Repeated(name.to_owned()));
    }
    *slot = Some(value);
    Ok(())
}

/// Inserts `value` under `token`, unless `values` already has it, which the file set earlier in
/// the section as `name`.
fn insert_new(
    values: &mut BTreeMap<Token, Value>,
    token: Token,
    value: Value,
    name: &str,
) -> Result<(), Problem> {
    match values.entry(token) {
        Entry::Vacant(slot) => {
            slot.insert(value);
            Ok(())
        }
        Entry::Occupied(_) => Err(Problem::Repeated(name.to_owned())),
    }
}

fn write_plugins(f: &mut fmt::Formatter<'_>, layer: &Layer, section: Option<Mode>) -> fmt::Result {
    for ((name, mode), value) in layer.plugin_values.iter() {
        if *mode == section {
            writeln!(f, "\"{name}\" = \"{value}\"")?;
        }
    }
    Ok(())
}

/// Writes one `name = value` line for each value, with a number as it stands and anything else
/// in quotes.
fn write_values(f: &mut fmt::Formatter<'_>, values: &BTreeMap<Token, Value>) -> fmt::Result {
    for (token, value) in values {
        let text = value.to_string();
        if read_number(&text).is_some() {
            writeln!(f, "{} = {text}", token.name())?;
        } else {
            writeln!(f, "{} = \"{text}\"", token.name())?;
        }
    }
    Ok(())
}

/// The text between the double quotes `value` starts and ends with.
fn unquote(value: &str) -> Option<&str> {
    value.strip_prefix('"')?.strip_suffix('"')
}
