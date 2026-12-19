//! The preferences file: a subset of TOML read through `achart-workspace`'s shared reader
//! (ADR 0056, ADR 0062).
//!
//! ```toml
//! version = 2
//!
//! [app]
//! theme = "dark"
//!
//! [keys]
//! "control+k" = "plugin/achart.marker/mark"
//! "primary+shift+z" = "app/redo"
//! j = ""
//!
//! [settings-versions]
//! "achart.sma" = 1
//!
//! [plugin."achart.sma"]
//! period = 20
//!
//! [plugin."achart.sma".timeframe."1h"]
//! period = 50
//!
//! [plugin."achart.sma".symbol."BTC/USD".timeframe."1h"]
//! period = 9
//! ```
//!
//! The first line that isn't blank or a comment is `version = 2`. Then come the sections:
//! `[app]` with the app's settings, `[keys]` with the user's changes to the keybindings,
//! `[settings-versions]` with the settings version each plugin's values were written for, and a
//! `[plugin."<id>"]` for each plugin, holding your defaults for every symbol and timeframe. A
//! plugin's values for one symbol, one timeframe or both go in `[plugin."<id>".symbol."<symbol>"]`,
//! `[plugin."<id>".timeframe."<timeframe>"]` and `[plugin."<id>".symbol."<symbol>".timeframe."<timeframe>"]`,
//! as a share file of your defaults nests them. A plugin that `[settings-versions]` doesn't
//! list, as in every section of a version 1 file, holds the settings a new node started with,
//! defaults included, and reads as settings version 1.
//!
//! A line holds one `name = value`, where the name is bare (letters, digits, `-` and `_`) or a
//! quoted string. A setting's value is `true`, `false`, an integer, a float (with a `.` or an
//! exponent, or `inf`, `-inf` or `nan`) or a quoted string with TOML's escapes. In `[keys]`, the
//! name is a chord as [`chord_text`](crate::keymap::chord_text) writes it, and the value names the
//! command it runs, `app/<command>` or `plugin/<plugin>/<command>`, or is empty to run nothing. A
//! chord with `primary` keeps it, so the file binds Command on macOS and Control elsewhere
//! wherever it is copied.
//!
//! Version 1 has no `[settings-versions]` and no variants.
//!
//! The user edits the file by hand, so a line that doesn't read costs that line only: the reader
//! keeps the rest and lists the line, and a header that doesn't read costs its section. Writing
//! the file drops comments and the lines that didn't read, and always writes version 2.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use achart_abi::{Setting, Settings};
use achart_host::manifest::valid_id;
use achart_workspace::share::DefaultsVariant;
use achart_workspace::toml::{
    KeySegment, LineEvent, TomlLine, TomlValue, format_key, format_setting, format_string,
    parse_bytes,
};

use super::{DamagedLine, Values};
use crate::keymap::{CommandRef, KeyOverride, KeyOverrides, Owner, chord_from_text, chord_text};

/// The version of the file's layout this app writes.
const VERSION: i64 = 2;

/// What the version line should be.
const EXPECTED_VERSION: &str = "`version = 2` first";

/// What a line in `[keys]` should be.
const EXPECTED_KEY: &str =
    "`\"<chord>\" = \"app/<command>\"`, `\"plugin/<plugin>/<command>\"` or `\"\"`";

/// What a line in `[settings-versions]` should be.
const EXPECTED_SETTINGS_VERSION: &str = "`\"<plugin>\" = <settings version from 1>`";

/// What a section header should be.
const EXPECTED_SECTION: &str = "a section: `[app]`, `[keys]`, `[settings-versions]` or \
     `[plugin.\"<id>\"]`, with `.symbol.\"<symbol>\"`, `.timeframe.\"<timeframe>\"` or both";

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
    /// `[settings-versions]`, the settings version each plugin's values were written for.
    SettingsVersions,
    /// `[plugin."<id>"]`, your defaults for the plugin, or with a variant those for one symbol,
    /// timeframe or both.
    Plugin {
        /// The plugin's id.
        plugin: String,
        /// The symbol, timeframe or both, or `None` for every symbol and timeframe.
        variant: Option<DefaultsVariant>,
    },
}

/// The layouts the reader knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layout {
    /// Version 1, with no settings versions and no variants.
    Version1,
    /// Version 2.
    Version2,
}

/// What the first line that isn't blank or a comment is.
enum VersionLine {
    /// `version = 1` or `version = 2`.
    Known(Layout),
    /// The version of another layout.
    Other,
    /// A `version` line whose value isn't an integer.
    Damaged,
    /// Not a version line.
    Missing,
}

/// The text of the file holding `values`, in version 2. Writing to a `String` can't fail, so
/// the results of `writeln!` here and below are dropped.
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
            format_key(&chord_text(&change.chord)),
            format_string(&command)
        );
    }
    text.push_str("\n[settings-versions]\n");
    for (plugin, section) in &values.plugins {
        if let Some(version) = section.version {
            let _infallible = writeln!(text, "{} = {version}", format_string(plugin));
        }
    }
    for (plugin, section) in &values.plugins {
        let header = format!("plugin.{}", format_string(plugin));
        let _infallible = writeln!(text, "\n[{header}]");
        write_settings(&mut text, &section.values);
        for (variant, settings) in &section.variants {
            let _infallible = writeln!(text, "\n[{header}{}]", variant_header(variant));
            write_settings(&mut text, settings);
        }
    }
    text
}

/// Whether `bytes` are a version 1 file: their first line that isn't blank or a comment is
/// `version = 1`.
pub(super) fn is_version_1(bytes: &[u8]) -> bool {
    parse_bytes(bytes)
        .map(|(_, event)| event)
        .find(|event| !matches!(event, LineEvent::Blank))
        .is_some_and(|event| matches!(version_line(&event), VersionLine::Known(Layout::Version1)))
}

/// The values in `bytes`, leaving out each line that doesn't read. `Err` only if the version
/// line names a layout other than these, such as one a newer app wrote, whose lines this reader
/// can't know the meaning of.
pub(super) fn parse(bytes: &[u8]) -> Result<Parsed, DamagedLine> {
    let mut reader = Reader {
        values: Values::default(),
        layout: Layout::Version2,
        section: Some(Section::Top),
        seen: BTreeSet::new(),
        keys: Vec::new(),
        chords: BTreeSet::new(),
        versions: BTreeMap::new(),
    };
    let mut damaged = Vec::new();
    let mut versioned = false;
    for (line, event) in parse_bytes(bytes) {
        let damage = |expected| DamagedLine { line, expected };
        match event {
            LineEvent::Blank => continue,
            LineEvent::NotUtf8 => {
                damaged.push(damage("UTF-8 text"));
                continue;
            }
            LineEvent::InvalidSection | LineEvent::InvalidEntry | LineEvent::Line(_) => {}
        }
        if !versioned {
            versioned = true;
            match version_line(&event) {
                VersionLine::Known(layout) => {
                    reader.layout = layout;
                    continue;
                }
                VersionLine::Other => return Err(damage(EXPECTED_VERSION)),
                VersionLine::Damaged => {
                    damaged.push(damage(EXPECTED_VERSION));
                    continue;
                }
                // Without its version line, the file is read as this layout, from this line on.
                VersionLine::Missing => damaged.push(damage(EXPECTED_VERSION)),
            }
        }
        if let Err(expected) = reader.read(event) {
            damaged.push(damage(expected));
        }
    }
    let mut values = reader.values;
    values.keys = KeyOverrides::from_unique(reader.keys);
    // A `[settings-versions]` line for a plugin with no section is ignored: there are no
    // values for it to apply to.
    for (plugin, version) in reader.versions {
        if let Some(section) = values.plugins.get_mut(&plugin) {
            section.version = Some(version);
        }
    }
    Ok(Parsed { values, damaged })
}

fn version_line(event: &LineEvent) -> VersionLine {
    match event {
        LineEvent::Line(TomlLine::Entry { key, value }) if matches!(key.as_slice(), [segment] if segment.text == "version") => {
            match value {
                TomlValue::Int(1) => VersionLine::Known(Layout::Version1),
                TomlValue::Int(2) => VersionLine::Known(Layout::Version2),
                TomlValue::Int(_) => VersionLine::Other,
                TomlValue::Bool(_)
                | TomlValue::F64(_)
                | TomlValue::Str(_)
                | TomlValue::Array(_) => VersionLine::Damaged,
            }
        }
        LineEvent::Blank
        | LineEvent::NotUtf8
        | LineEvent::InvalidSection
        | LineEvent::InvalidEntry
        | LineEvent::Line(_) => VersionLine::Missing,
    }
}

/// The values of the lines read so far.
struct Reader {
    values: Values,
    /// The layout the version line named, which decides the sections a header may name.
    layout: Layout,
    /// The section the lines go in, or `None` after a header that didn't read, whose lines are
    /// left out.
    section: Option<Section>,
    seen: BTreeSet<Section>,
    /// The key overrides, each chord once, which `chords` holds as text to find in `O(log n)`:
    /// [`KeyOverrides::set`] searches its list, which makes a file of many keys slow to read.
    keys: Vec<KeyOverride>,
    chords: BTreeSet<String>,
    /// The lines of `[settings-versions]`, which apply to the plugins' sections at the end, since
    /// a section may come before or after them.
    versions: BTreeMap<String, u32>,
}

impl Reader {
    /// Reads one parsed line event, or says what it should have been.
    fn read(&mut self, event: LineEvent) -> Result<(), &'static str> {
        match event {
            LineEvent::Blank | LineEvent::NotUtf8 => Ok(()),
            LineEvent::InvalidSection => {
                self.section = None;
                Err(EXPECTED_SECTION)
            }
            LineEvent::Line(TomlLine::Section(segments)) => self.read_header(&segments),
            LineEvent::InvalidEntry => {
                if self.section.is_none() {
                    Ok(())
                } else {
                    Err("`name = value`")
                }
            }
            LineEvent::Line(TomlLine::Entry { key, value }) => self.read_entry(&key, &value),
        }
    }

    fn read_entry(&mut self, key: &[KeySegment], value: &TomlValue) -> Result<(), &'static str> {
        let Some(section) = &self.section else {
            return Ok(());
        };
        let ([name], Some(value)) = (key, value.to_setting()) else {
            return Err("`name = value`");
        };
        let name = name.text.clone();
        match section {
            Section::Top => Err("a section header"),
            Section::App => add_setting(&mut self.values.app, name, value),
            Section::Plugin { plugin, variant } => {
                let section = self.values.plugins.entry(plugin.clone()).or_default();
                let settings = match variant {
                    None => &mut section.values,
                    Some(variant) => section.variants.entry(variant.clone()).or_default(),
                };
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
            Section::SettingsVersions => {
                let version = match value {
                    Setting::Int(version) => u32::try_from(version).ok().filter(|&v| v >= 1),
                    Setting::Bool(_) | Setting::F64(_) | Setting::Str(_) => None,
                };
                let version = version
                    .filter(|_| valid_id(&name))
                    .ok_or(EXPECTED_SETTINGS_VERSION)?;
                if self.versions.insert(name, version).is_some() {
                    return Err("each plugin once");
                }
                Ok(())
            }
        }
    }

    /// Starts the section `segments` names. A section that comes again goes on where it left off,
    /// and its second header is reported.
    fn read_header(&mut self, segments: &[KeySegment]) -> Result<(), &'static str> {
        let Some(section) = parse_section(segments, self.layout) else {
            self.section = None;
            return Err(EXPECTED_SECTION);
        };
        if let Section::Plugin { plugin, variant } = &section {
            let entry = self.values.plugins.entry(plugin.clone()).or_default();
            if let Some(variant) = variant {
                entry.variants.entry(variant.clone()).or_default();
            }
        }
        self.section = Some(section.clone());
        if self.seen.insert(section) {
            Ok(())
        } else {
            Err("each section once")
        }
    }
}

/// The part of a section header after `plugin."<id>"` that names `variant`.
fn variant_header(variant: &DefaultsVariant) -> String {
    match variant {
        DefaultsVariant::Timeframe(timeframe) => format!(".timeframe.{}", format_string(timeframe)),
        DefaultsVariant::Symbol(symbol) => format!(".symbol.{}", format_string(symbol)),
        DefaultsVariant::Both { symbol, timeframe } => format!(
            ".symbol.{}.timeframe.{}",
            format_string(symbol),
            format_string(timeframe)
        ),
    }
}

fn write_settings(text: &mut String, settings: &Settings) {
    for (name, value) in settings.iter() {
        let _infallible = writeln!(text, "{} = {}", format_key(name), format_setting(value));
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

/// Maps parsed TOML header segments onto a preferences [`Section`] of `layout`.
fn parse_section(segments: &[KeySegment], layout: Layout) -> Option<Section> {
    let [first, rest @ ..] = segments else {
        return None;
    };
    if first.quoted {
        return None;
    }
    match (first.text.as_str(), rest) {
        ("app", []) => Some(Section::App),
        ("keys", []) => Some(Section::Keys),
        ("settings-versions", []) if layout == Layout::Version2 => Some(Section::SettingsVersions),
        ("plugin", [plugin, variant @ ..]) if plugin.quoted && valid_id(&plugin.text) => {
            let variant = if variant.is_empty() {
                None
            } else if layout == Layout::Version1 {
                return None;
            } else {
                Some(parse_variant(variant)?)
            };
            Some(Section::Plugin {
                plugin: plugin.text.clone(),
                variant,
            })
        }
        _ => None,
    }
}

/// The variant `.symbol."<symbol>"`, `.timeframe."<timeframe>"` or both name, as a share file
/// of your defaults reads them.
fn parse_variant(segments: &[KeySegment]) -> Option<DefaultsVariant> {
    let named = |segment: &KeySegment, name: &str| !segment.quoted && segment.text == name;
    match segments {
        [kind, value] if named(kind, "symbol") && !value.text.is_empty() => {
            Some(DefaultsVariant::Symbol(value.text.clone()))
        }
        [kind, value] if named(kind, "timeframe") && !value.text.is_empty() => {
            Some(DefaultsVariant::Timeframe(value.text.clone()))
        }
        [symbol_kind, symbol, timeframe_kind, timeframe]
            if named(symbol_kind, "symbol")
                && named(timeframe_kind, "timeframe")
                && !symbol.text.is_empty()
                && !timeframe.text.is_empty() =>
        {
            Some(DefaultsVariant::Both {
                symbol: symbol.text.clone(),
                timeframe: timeframe.text.clone(),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
