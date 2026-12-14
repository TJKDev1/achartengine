//! The preferences file: a subset of TOML (ADR 0056).
//!
//! ```toml
//! version = 1
//!
//! [app]
//! theme = "dark"
//!
//! [keys]
//! "control+k" = "plugin/achart.marker/mark"
//! "primary+shift+z" = "app/redo"
//! j = ""
//!
//! [plugin."achart.sma"]
//! period = 20
//! ```
//!
//! The first line that isn't blank or a comment is `version = 1`. Then come the sections:
//! `[app]` with the app's settings, `[keys]` with the user's changes to the keybindings, and a
//! `[plugin."<id>"]` for each plugin. A line holds one `name = value`, where the name is
//! bare (letters, digits, `-` and `_`) or a quoted string. A setting's value is `true`, `false`,
//! an integer, a float (with a `.` or an exponent, or `inf`, `-inf` or `nan`) or a quoted string
//! with TOML's escapes. In `[keys]`, the name is a chord as
//! [`chord_text`](crate::keymap::chord_text) writes it, and the value names the command it runs,
//! `app/<command>` or `plugin/<plugin>/<command>`, or is empty to run nothing. A chord with
//! `primary` keeps it, so the file binds Command on macOS and Control elsewhere wherever it is
//! copied.
//!
//! The user edits the file by hand, so a line that doesn't read costs that line only: the reader
//! keeps the rest and lists the line, and a header that doesn't read costs its section. Writing
//! the file drops comments and the lines that didn't read.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use achart_abi::{Setting, Settings};
use achart_host::manifest::valid_id;

use super::DamagedLine;
use super::Values;
use crate::keymap::{CommandRef, KeyOverride, KeyOverrides, Owner, chord_from_text, chord_text};

/// The version of the file's layout.
const VERSION: i64 = 1;

/// What the version line should be.
const EXPECTED_VERSION: &str = "`version = 1` first";

/// What a line in `[keys]` should be.
const EXPECTED_KEY: &str =
    "`\"<chord>\" = \"app/<command>\"`, `\"plugin/<plugin>/<command>\"` or `\"\"`";

/// What a file reads as: the values of the lines that read, and the lines that didn't.
#[derive(Debug)]
pub(super) struct Parsed {
    pub(super) values: Values,
    pub(super) damaged: Vec<DamagedLine>,
}

/// The section a line belongs to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    /// Before the first header, where the version goes.
    Top,
    /// `[app]`, the app's settings.
    App,
    /// `[keys]`, the user's changes to the keybindings.
    Keys,
    /// `[plugin."<id>"]`, the settings a new node of the plugin starts with.
    Plugin(String),
}

/// What the first line that isn't blank or a comment is.
enum VersionLine {
    /// `version = 1`.
    Current,
    /// The version of another layout.
    Other,
    /// A `version` line whose value isn't an integer.
    Damaged,
    /// Not a version line.
    Missing,
}

/// The text of the file holding `values`. Writing to a `String` can't fail, so the results of
/// `writeln!` here and below are dropped.
pub(super) fn write(values: &Values) -> String {
    let mut text = format!("version = {VERSION}\n");
    text.push_str("\n[app]\n");
    write_settings(&mut text, &values.app);
    text.push_str("\n[keys]\n");
    for change in values.keys.iter() {
        let command = change
            .command
            .as_ref()
            .map_or_else(String::new, command_text);
        let _infallible = writeln!(
            text,
            "{} = {}",
            key(&chord_text(&change.chord)),
            quoted(&command)
        );
    }
    for (plugin, settings) in &values.plugins {
        let _infallible = writeln!(text, "\n[plugin.{}]", quoted(plugin));
        write_settings(&mut text, settings);
    }
    text
}

/// The values in `bytes`, leaving out each line that doesn't read. `Err` only if the version
/// line names a layout other than this one, whose lines this reader can't know the meaning of.
pub(super) fn parse(bytes: &[u8]) -> Result<Parsed, DamagedLine> {
    // Some editors on Windows start a UTF-8 file with a byte order mark.
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let mut reader = Reader {
        values: Values::default(),
        section: Some(Section::Top),
        seen: BTreeSet::new(),
        keys: Vec::new(),
        chords: BTreeSet::new(),
    };
    let mut damaged = Vec::new();
    let mut versioned = false;
    for (line, content) in (1..).zip(bytes.split(|&byte| byte == b'\n')) {
        let damage = |expected| DamagedLine { line, expected };
        let Ok(content) = str::from_utf8(content) else {
            damaged.push(damage("UTF-8 text"));
            continue;
        };
        let content = content.trim();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        if !versioned {
            versioned = true;
            match version_line(content) {
                VersionLine::Current => continue,
                VersionLine::Other => return Err(damage(EXPECTED_VERSION)),
                VersionLine::Damaged => {
                    damaged.push(damage(EXPECTED_VERSION));
                    continue;
                }
                // Without its version line, the file is read as this layout, from this line on.
                VersionLine::Missing => damaged.push(damage(EXPECTED_VERSION)),
            }
        }
        if let Err(expected) = reader.read(content) {
            damaged.push(damage(expected));
        }
    }
    let mut values = reader.values;
    values.keys = KeyOverrides::from_unique(reader.keys);
    Ok(Parsed { values, damaged })
}

fn version_line(content: &str) -> VersionLine {
    match parse_entry(content) {
        Some((name, value)) if name == "version" => match value {
            Setting::Int(VERSION) => VersionLine::Current,
            Setting::Int(_) => VersionLine::Other,
            Setting::Bool(_) | Setting::F64(_) | Setting::Str(_) => VersionLine::Damaged,
        },
        Some(_) | None => VersionLine::Missing,
    }
}

/// The values of the lines read so far.
struct Reader {
    values: Values,
    /// The section the lines go in, or `None` after a header that didn't read, whose lines are
    /// left out.
    section: Option<Section>,
    seen: BTreeSet<Section>,
    /// The key overrides, each chord once, which `chords` holds as text to find in `O(log n)`:
    /// [`KeyOverrides::set`] searches its list, which makes a file of many keys slow to read.
    keys: Vec<KeyOverride>,
    chords: BTreeSet<String>,
}

impl Reader {
    /// Reads `content`, a line that isn't blank or a comment, or says what it should have been.
    fn read(&mut self, content: &str) -> Result<(), &'static str> {
        if content.starts_with('[') {
            return self.read_header(content);
        }
        let Some(section) = &self.section else {
            return Ok(());
        };
        let (name, value) = parse_entry(content).ok_or("`name = value`")?;
        match section {
            Section::Top => Err("a section header"),
            Section::App => add_setting(&mut self.values.app, name, value),
            Section::Plugin(plugin) => {
                let settings = self.values.plugins.entry(plugin.clone()).or_default();
                add_setting(settings, name, value)
            }
            Section::Keys => {
                let change = parse_key(&name, &value).ok_or(EXPECTED_KEY)?;
                if !self.chords.insert(chord_text(&change.chord)) {
                    return Err("each chord once");
                }
                self.keys.push(change);
                Ok(())
            }
        }
    }

    /// Starts the section `content` names. A section that comes again goes on where it left off,
    /// and its second header is reported.
    fn read_header(&mut self, content: &str) -> Result<(), &'static str> {
        let Some(section) = parse_header(content) else {
            self.section = None;
            return Err("a section: `[app]`, `[keys]` or `[plugin.\"<id>\"]`");
        };
        if let Section::Plugin(plugin) = &section {
            self.values.plugins.entry(plugin.clone()).or_default();
        }
        self.section = Some(section.clone());
        if self.seen.insert(section) {
            Ok(())
        } else {
            Err("each section once")
        }
    }
}

fn write_settings(text: &mut String, settings: &Settings) {
    for (name, value) in settings.iter() {
        let value = match value {
            Setting::Bool(value) => value.to_string(),
            Setting::Int(value) => value.to_string(),
            Setting::F64(value) => float(*value),
            Setting::Str(value) => quoted(value),
        };
        let _infallible = writeln!(text, "{} = {value}", key(name));
    }
}

/// Adds `name` to `settings`, unless it's there already.
fn add_setting(settings: &mut Settings, name: String, value: Setting) -> Result<(), &'static str> {
    if settings.get(&name).is_some() {
        return Err("each setting once");
    }
    *settings = std::mem::take(settings).with(name, value);
    Ok(())
}

/// The change of `chord` to `command`, or `None` if either doesn't read.
fn parse_key(chord: &str, command: &Setting) -> Option<KeyOverride> {
    let chord = chord_from_text(chord)?;
    let Setting::Str(command) = command else {
        return None;
    };
    let command = if command.is_empty() {
        None
    } else {
        Some(command_from_text(command)?)
    };
    Some(KeyOverride { chord, command })
}

fn command_text(command: &CommandRef) -> String {
    match &command.owner {
        Owner::App => format!("app/{}", command.command),
        Owner::Plugin(plugin) => format!("plugin/{plugin}/{}", command.command),
    }
}

/// The command `app/<command>` or `plugin/<plugin>/<command>` names. Ids can't hold a `/`.
fn command_from_text(text: &str) -> Option<CommandRef> {
    let (owner, command) = if let Some(command) = text.strip_prefix("app/") {
        (Owner::App, command)
    } else {
        let (plugin, command) = text.strip_prefix("plugin/")?.split_once('/')?;
        if !valid_id(plugin) {
            return None;
        }
        (Owner::Plugin(plugin.into()), command)
    };
    valid_id(command).then(|| CommandRef {
        owner,
        command: command.into(),
    })
}

/// The section a `[...]` line names, with spaces and a comment allowed as TOML allows them.
fn parse_header(line: &str) -> Option<Section> {
    let inner = line.strip_prefix('[')?.trim_start();
    let (section, rest) = if let Some(rest) = inner.strip_prefix("app") {
        (Section::App, rest)
    } else if let Some(rest) = inner.strip_prefix("keys") {
        (Section::Keys, rest)
    } else {
        let quoted = inner
            .strip_prefix("plugin")?
            .trim_start()
            .strip_prefix('.')?;
        let (plugin, rest) = take_string(quoted.trim_start())?;
        if !valid_id(&plugin) {
            return None;
        }
        (Section::Plugin(plugin), rest)
    };
    let rest = rest.trim_start().strip_prefix(']')?.trim_start();
    (rest.is_empty() || rest.starts_with('#')).then_some(section)
}

/// The name and value of a `name = value` line.
fn parse_entry(line: &str) -> Option<(String, Setting)> {
    let (name, rest) = take_key(line)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let (value, rest) = if rest.starts_with('"') {
        let (text, rest) = take_string(rest)?;
        (Setting::Str(text), rest)
    } else {
        let end = rest.find([' ', '\t', '#']).unwrap_or(rest.len());
        let (token, rest) = rest.split_at_checked(end)?;
        (parse_scalar(token)?, rest)
    };
    let rest = rest.trim_start();
    (rest.is_empty() || rest.starts_with('#')).then_some((name, value))
}

fn parse_scalar(token: &str) -> Option<Setting> {
    match token {
        "true" => return Some(Setting::Bool(true)),
        "false" => return Some(Setting::Bool(false)),
        _ => {}
    }
    if let Ok(int) = token.parse::<i64>() {
        return Some(Setting::Int(int));
    }
    let unsigned = token.trim_start_matches(['+', '-']);
    let number = unsigned
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'));
    if number || matches!(unsigned, "inf" | "nan") {
        token.parse::<f64>().ok().map(Setting::F64)
    } else {
        None
    }
}

/// A bare or quoted name at the start of `text`, and the text after it.
fn take_key(text: &str) -> Option<(String, &str)> {
    if text.starts_with('"') {
        return take_string(text);
    }
    let end = text.find(|c: char| !bare(c)).unwrap_or(text.len());
    let (name, rest) = text.split_at_checked(end)?;
    (!name.is_empty()).then(|| (name.into(), rest))
}

/// The quoted string at the start of `text`, unescaped, and the text after it.
fn take_string(text: &str) -> Option<(String, &str)> {
    let mut chars = text.strip_prefix('"')?.char_indices();
    let mut string = String::new();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((string, text.get(at + 2..)?)),
            '\\' => string.push(unescape(&mut chars)?),
            _ => string.push(c),
        }
    }
    None
}

/// The character an escape stands for, after its `\`.
fn unescape(chars: &mut std::str::CharIndices<'_>) -> Option<char> {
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
    let mut code = 0;
    for _ in 0..digits {
        code = code * 16 + chars.next()?.1.to_digit(16)?;
    }
    char::from_u32(code)
}

fn bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// `name` bare if it can be, or quoted.
fn key(name: &str) -> String {
    if !name.is_empty() && name.chars().all(bare) {
        name.into()
    } else {
        quoted(name)
    }
}

/// `text` as a quoted string, with `"`, `\` and control characters escaped.
fn quoted(text: &str) -> String {
    let mut quoted = String::from('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            c if c.is_control() => {
                let _infallible = write!(quoted, "\\u{:04x}", u32::from(c));
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// `value` as a TOML float, which always has a `.` or an exponent.
fn float(value: f64) -> String {
    if value.is_nan() {
        "nan".into()
    } else if value.is_infinite() {
        // `inf` or `-inf`, which TOML spells the same.
        value.to_string()
    } else {
        // Debug writes the shortest digits that read back as the same value, with a `.0` on a
        // whole number.
        format!("{value:?}")
    }
}

#[cfg(test)]
mod tests;
