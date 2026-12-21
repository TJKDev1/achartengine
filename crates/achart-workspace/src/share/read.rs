//! Share file parser built on [`crate::toml`].

use alloc::borrow::ToOwned;
use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use achart_abi::Settings;
use achart_abi::manifest::valid_id;
use achart_abi::services::VersionRange;
use achart_draw::theme::{Layer, Mode, Modes, ThemeFile, Token, Value};

use crate::toml::{KeySegment, LineEvent, TomlLine, TomlValue, format_float, parse_bytes};

use super::{
    DefaultsShare, DefaultsVariant, LayoutDirection, LayoutShare, MAX_SHARE_BYTES,
    MAX_SHARE_WARNINGS, PluginNeed, PresetShare, ReadShare, SHARE_FORMAT_VERSION, SetupShare,
    ShareBody, ShareError, ShareFile, ShareHeader, ShareKind, ShareWarning, StudyInput, StudyNode,
    StudySetShare, insert_setting_once, is_host_only_token, valid_relative_path,
};

/// Section and top-level names forbidden in share files (ADR 0062 "What shared files can't do").
const FORBIDDEN_ROOTS: [&str; 13] = [
    "keys",
    "keybindings",
    "grants",
    "permissions",
    "secrets",
    "user-hosts",
    "user_hosts",
    "arm",
    "arming",
    "install",
    "plugins",
    "wasm",
    "module",
];

/// Keys forbidden inside `[needs."<id>"]`.
const FORBIDDEN_NEED_KEYS: [&str; 12] = [
    "url",
    "wasm",
    "module",
    "path",
    "source",
    "permissions",
    "grants",
    "secrets",
    "hosts",
    "user-hosts",
    "user_hosts",
    "arming",
];

/// Active section context during pass 2.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ActiveSection {
    Top,
    Need(String),
    ThemeMode(Mode),
    Settings {
        plugin: String,
        variant: Option<DefaultsVariant>,
    },
    StudyNode {
        name: String,
        sub: StudySub,
    },
    LayoutWindow {
        window: String,
        chart: Option<String>,
    },
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum StudySub {
    Main,
    Values,
    Inputs,
}

/// Typed key for duplicate-section detection (avoids string-delimiter collisions).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SectionKey {
    Need(String),
    ThemeMode(Mode),
    Preset(String),
    Defaults(String, Option<DefaultsVariant>),
    StudyNode(String, StudySub),
    LayoutWindow(String, Option<String>),
}

/// One parsed `key = value` line with its 1-based line number.
#[derive(Clone, Copy)]
struct EntryLine<'a> {
    line: usize,
    key: &'a [KeySegment],
    value: &'a TomlValue,
}

/// Parses `bytes` into a [`ReadShare`].
pub(super) fn parse(name: &str, bytes: &[u8]) -> Result<ReadShare, ShareError> {
    if bytes.len() > MAX_SHARE_BYTES {
        return Err(ShareError::TooLarge { len: bytes.len() });
    }
    let lines = collect_lines(bytes)?;
    let (format, kind) = scan_header(&lines)?;
    let mut state = ParseState::new(name, format, kind);
    for (line, item) in &lines {
        state.feed(*line, item)?;
    }
    state.finish()
}

/// Pass 1: tokenize every non-blank line, rejecting invalid UTF-8 and syntax errors.
fn collect_lines(bytes: &[u8]) -> Result<Vec<(usize, TomlLine)>, ShareError> {
    let mut out = Vec::new();
    for (line, event) in parse_bytes(bytes) {
        match event {
            LineEvent::Blank => {}
            LineEvent::NotUtf8 => return Err(ShareError::NotUtf8 { line }),
            LineEvent::InvalidSection | LineEvent::InvalidEntry => {
                return Err(ShareError::Syntax { line });
            }
            LineEvent::Line(parsed) => out.push((line, parsed)),
        }
    }
    Ok(out)
}

/// Scans top-level lines before the first section for `about.format` and `about.kind`.
fn scan_header(lines: &[(usize, TomlLine)]) -> Result<(u32, ShareKind), ShareError> {
    let mut format: Option<u32> = None;
    let mut kind: Option<ShareKind> = None;
    for (line, item) in lines {
        match item {
            TomlLine::Section(_) => break,
            TomlLine::Entry { key, value } => {
                let Some(about_field) = about_field_name(key) else {
                    continue;
                };
                if about_field == "format" {
                    set_format(*line, value, &mut format)?;
                } else if about_field == "kind" {
                    set_kind(*line, value, &mut kind)?;
                }
            }
        }
    }
    Ok((
        format.unwrap_or(SHARE_FORMAT_VERSION),
        kind.unwrap_or(ShareKind::Theme),
    ))
}

fn set_format(line: usize, value: &TomlValue, slot: &mut Option<u32>) -> Result<(), ShareError> {
    if slot.is_some() {
        return Err(ShareError::DuplicateKey {
            line,
            key: "about.format".into(),
        });
    }
    let Some(num) = value.as_int() else {
        return Err(ShareError::InvalidField {
            line,
            field: "about.format".into(),
            expected: "integer 1",
        });
    };
    if num != i64::from(SHARE_FORMAT_VERSION) {
        return Err(ShareError::UnsupportedFormat { line, format: num });
    }
    *slot = Some(SHARE_FORMAT_VERSION);
    Ok(())
}

fn set_kind(
    line: usize,
    value: &TomlValue,
    slot: &mut Option<ShareKind>,
) -> Result<(), ShareError> {
    if slot.is_some() {
        return Err(ShareError::DuplicateKey {
            line,
            key: "about.kind".into(),
        });
    }
    let Some(text) = value.as_str() else {
        return Err(ShareError::InvalidField {
            line,
            field: "about.kind".into(),
            expected: "a share kind string",
        });
    };
    let parsed = ShareKind::from_name(text).ok_or_else(|| ShareError::UnknownKind {
        line,
        kind: text.into(),
    })?;
    *slot = Some(parsed);
    Ok(())
}

/// Mutable accumulation state for pass 2.
struct ParseState {
    kind: ShareKind,
    header: ShareHeader,
    section: ActiveSection,
    seen_sections: BTreeSet<SectionKey>,
    seen_need_fields: BTreeMap<String, BTreeSet<String>>,
    warnings: Vec<ShareWarning>,
    theme: ThemeFile,
    // A share can be 1 MiB. Accumulate in a tree so reverse name order stays cheap.
    plugin_values: BTreeMap<(String, Option<Mode>), Value>,
    preset: Option<PresetShare>,
    defaults: DefaultsShare,
    study_set: StudySetShare,
    study_fields_seen: BTreeMap<String, BTreeSet<String>>,
    layout: LayoutShare,
    layout_fields_seen: BTreeMap<(String, Option<String>), BTreeSet<String>>,
    setup: SetupShare,
    setup_fields_seen: BTreeSet<String>,
}

impl ParseState {
    fn new(name: &str, format: u32, kind: ShareKind) -> Self {
        let mut header = ShareHeader::new();
        header.format = format;
        let mut layer = Layer::new(name);
        layer.trusted = false;
        Self {
            kind,
            header,
            section: ActiveSection::Top,
            seen_sections: BTreeSet::new(),
            seen_need_fields: BTreeMap::new(),
            warnings: Vec::new(),
            theme: ThemeFile {
                layer,
                ..ThemeFile::default()
            },
            plugin_values: BTreeMap::new(),
            preset: None,
            defaults: DefaultsShare::default(),
            study_set: StudySetShare::default(),
            study_fields_seen: BTreeMap::new(),
            layout: LayoutShare::default(),
            layout_fields_seen: BTreeMap::new(),
            setup: SetupShare::default(),
            setup_fields_seen: BTreeSet::new(),
        }
    }

    fn warn(&mut self, warning: ShareWarning) {
        if self.warnings.len() < MAX_SHARE_WARNINGS {
            self.warnings.push(warning);
        }
    }

    fn feed(&mut self, line: usize, item: &TomlLine) -> Result<(), ShareError> {
        match item {
            TomlLine::Section(segments) => self.enter_section(line, segments),
            TomlLine::Entry { key, value } => self.handle_entry(EntryLine { line, key, value }),
        }
    }

    fn enter_section(&mut self, line: usize, segments: &[KeySegment]) -> Result<(), ShareError> {
        let display = join_segments(segments);
        if is_forbidden_root(segments) {
            self.section = ActiveSection::Ignored;
            self.warn(ShareWarning::ForbiddenContent {
                line,
                name: display,
            });
            return Ok(());
        }
        if matches!(segments.first(), Some(seg) if !seg.quoted && seg.text == "needs") {
            return self.enter_needs(line, segments, &display);
        }
        let next = match self.kind {
            ShareKind::Theme | ShareKind::Overlay => {
                self.enter_theme_section(line, segments, &display)?
            }
            ShareKind::Preset => self.enter_preset_section(line, segments, &display)?,
            ShareKind::Defaults => self.enter_defaults_section(line, segments, &display)?,
            ShareKind::StudySet => self.enter_study_section(line, segments, &display)?,
            ShareKind::Layout => self.enter_layout_section(line, segments, &display)?,
            ShareKind::Setup => {
                self.warn(ShareWarning::UnknownSection {
                    line,
                    section: display,
                });
                ActiveSection::Ignored
            }
        };
        self.section = next;
        Ok(())
    }

    fn enter_needs(
        &mut self,
        line: usize,
        segments: &[KeySegment],
        display: &str,
    ) -> Result<(), ShareError> {
        let [_, plugin] = segments else {
            return Err(ShareError::InvalidField {
                line,
                field: display.into(),
                expected: "`[needs.\"<plugin-id>\"]`",
            });
        };
        if !valid_id(&plugin.text) {
            return Err(ShareError::InvalidPluginId {
                line,
                id: plugin.text.clone(),
            });
        }
        self.mark_section_once(line, SectionKey::Need(plugin.text.clone()), display)?;
        self.header
            .needs
            .insert(plugin.text.clone(), PluginNeed::new(VersionRange::any(), 1));
        self.section = ActiveSection::Need(plugin.text.clone());
        Ok(())
    }

    fn enter_theme_section(
        &mut self,
        line: usize,
        segments: &[KeySegment],
        display: &str,
    ) -> Result<ActiveSection, ShareError> {
        let mode = match segments {
            [seg] if !seg.quoted && seg.text == "light" => Mode::Light,
            [seg] if !seg.quoted && seg.text == "dark" => Mode::Dark,
            _ => {
                self.warn(ShareWarning::UnknownSection {
                    line,
                    section: display.into(),
                });
                return Ok(ActiveSection::Ignored);
            }
        };
        self.mark_section_once(line, SectionKey::ThemeMode(mode), display)?;
        Ok(ActiveSection::ThemeMode(mode))
    }

    fn enter_preset_section(
        &mut self,
        line: usize,
        segments: &[KeySegment],
        display: &str,
    ) -> Result<ActiveSection, ShareError> {
        let [head, plugin] = segments else {
            self.warn(ShareWarning::UnknownSection {
                line,
                section: display.into(),
            });
            return Ok(ActiveSection::Ignored);
        };
        if head.quoted || head.text != "settings" {
            self.warn(ShareWarning::UnknownSection {
                line,
                section: display.into(),
            });
            return Ok(ActiveSection::Ignored);
        }
        if !valid_id(&plugin.text) {
            return Err(ShareError::InvalidPluginId {
                line,
                id: plugin.text.clone(),
            });
        }
        self.mark_section_once(line, SectionKey::Preset(plugin.text.clone()), display)?;
        if let Some(existing) = &self.preset {
            return Err(ShareError::MultiplePluginsInPreset {
                line,
                first: existing.plugin.clone(),
                second: plugin.text.clone(),
            });
        }
        self.preset = Some(PresetShare {
            plugin: plugin.text.clone(),
            values: Settings::new(),
        });
        Ok(ActiveSection::Settings {
            plugin: plugin.text.clone(),
            variant: None,
        })
    }

    fn enter_defaults_section(
        &mut self,
        line: usize,
        segments: &[KeySegment],
        display: &str,
    ) -> Result<ActiveSection, ShareError> {
        if !matches!(segments.first(), Some(seg) if !seg.quoted && seg.text == "settings") {
            self.warn(ShareWarning::UnknownSection {
                line,
                section: display.into(),
            });
            return Ok(ActiveSection::Ignored);
        }
        let (plugin, variant) = parse_defaults_header(line, segments, display)?;
        self.mark_section_once(
            line,
            SectionKey::Defaults(plugin.clone(), variant.clone()),
            display,
        )?;
        let entry = self.defaults.plugins.entry(plugin.clone()).or_default();
        if let Some(variant) = &variant {
            entry.variants.entry(variant.clone()).or_default();
        }
        Ok(ActiveSection::Settings { plugin, variant })
    }

    fn enter_study_section(
        &mut self,
        line: usize,
        segments: &[KeySegment],
        display: &str,
    ) -> Result<ActiveSection, ShareError> {
        if !matches!(segments.first(), Some(seg) if !seg.quoted && seg.text == "node") {
            self.warn(ShareWarning::UnknownSection {
                line,
                section: display.into(),
            });
            return Ok(ActiveSection::Ignored);
        }
        let (name, sub) = match segments {
            [_, node] => (&node.text, StudySub::Main),
            [_, node, sub] if !sub.quoted && sub.text == "values" => (&node.text, StudySub::Values),
            [_, node, sub] if !sub.quoted && sub.text == "inputs" => (&node.text, StudySub::Inputs),
            _ => {
                self.warn(ShareWarning::UnknownSection {
                    line,
                    section: display.into(),
                });
                return Ok(ActiveSection::Ignored);
            }
        };
        if !valid_id(name) {
            return Err(ShareError::InvalidPluginId {
                line,
                id: name.clone(),
            });
        }
        self.mark_section_once(line, SectionKey::StudyNode(name.clone(), sub), display)?;
        self.study_set
            .nodes
            .entry(name.clone())
            .or_insert_with(|| StudyNode {
                plugin: String::new(),
                preset: None,
                values: Settings::new(),
                inputs: BTreeMap::new(),
            });
        Ok(ActiveSection::StudyNode {
            name: name.clone(),
            sub,
        })
    }

    fn enter_layout_section(
        &mut self,
        line: usize,
        segments: &[KeySegment],
        display: &str,
    ) -> Result<ActiveSection, ShareError> {
        if !matches!(segments.first(), Some(seg) if !seg.quoted && seg.text == "window") {
            self.warn(ShareWarning::UnknownSection {
                line,
                section: display.into(),
            });
            return Ok(ActiveSection::Ignored);
        }
        let (window, chart) = match segments {
            [_, win] if !win.text.is_empty() => (win.text.clone(), None),
            [_, win, mid, ch]
                if !win.text.is_empty()
                    && !mid.quoted
                    && mid.text == "chart"
                    && !ch.text.is_empty() =>
            {
                (win.text.clone(), Some(ch.text.clone()))
            }
            _ => {
                self.warn(ShareWarning::UnknownSection {
                    line,
                    section: display.into(),
                });
                return Ok(ActiveSection::Ignored);
            }
        };
        self.mark_section_once(
            line,
            SectionKey::LayoutWindow(window.clone(), chart.clone()),
            display,
        )?;
        let win = self.layout.windows.entry(window.clone()).or_default();
        if let Some(ch) = &chart {
            win.charts.entry(ch.clone()).or_default();
        }
        Ok(ActiveSection::LayoutWindow { window, chart })
    }

    fn mark_section_once(
        &mut self,
        line: usize,
        key: SectionKey,
        display: &str,
    ) -> Result<(), ShareError> {
        if !self.seen_sections.insert(key) {
            return Err(ShareError::DuplicateSection {
                line,
                section: display.into(),
            });
        }
        Ok(())
    }

    fn handle_entry(&mut self, entry: EntryLine<'_>) -> Result<(), ShareError> {
        let section = self.section.clone();
        match section {
            ActiveSection::Top => self.handle_top_entry(entry),
            ActiveSection::Need(plugin) => self.handle_need_entry(&plugin, entry),
            ActiveSection::ThemeMode(mode) => self.handle_theme_token(Some(mode), entry),
            ActiveSection::Settings { plugin, variant } => {
                self.handle_settings_entry(&plugin, variant.as_ref(), entry)
            }
            ActiveSection::StudyNode { name, sub } => self.handle_study_entry(&name, sub, entry),
            ActiveSection::LayoutWindow { window, chart } => {
                self.handle_layout_entry(&window, chart.as_deref(), entry)
            }
            ActiveSection::Ignored => Ok(()),
        }
    }

    fn handle_top_entry(&mut self, entry: EntryLine<'_>) -> Result<(), ShareError> {
        if let Some(field) = about_field_name(entry.key) {
            return self.handle_about_field(entry.line, field, entry.value);
        }
        if is_forbidden_root(entry.key) {
            self.warn(ShareWarning::ForbiddenContent {
                line: entry.line,
                name: join_segments(entry.key),
            });
            return Ok(());
        }
        match self.kind {
            ShareKind::Theme | ShareKind::Overlay => self.handle_theme_top(entry),
            ShareKind::Setup => self.handle_setup_entry(entry),
            ShareKind::Preset | ShareKind::Defaults | ShareKind::StudySet | ShareKind::Layout => {
                self.warn(ShareWarning::UnknownKey {
                    line: entry.line,
                    key: join_segments(entry.key),
                });
                Ok(())
            }
        }
    }

    fn handle_about_field(
        &mut self,
        line: usize,
        field: &str,
        value: &TomlValue,
    ) -> Result<(), ShareError> {
        if matches!(field, "format" | "kind") {
            return Ok(());
        }
        let slot = match field {
            "name" => &mut self.header.about.name,
            "author" => &mut self.header.about.author,
            "version" => &mut self.header.about.version,
            "description" => &mut self.header.about.description,
            "license" => &mut self.header.about.license,
            _ => {
                self.warn(ShareWarning::UnknownKey {
                    line,
                    key: format!("about.{field}"),
                });
                return Ok(());
            }
        };
        if slot.is_some() {
            return Err(ShareError::DuplicateKey {
                line,
                key: format!("about.{field}"),
            });
        }
        let text = expect_str(line, &format!("about.{field}"), value)?;
        *slot = Some(text);
        Ok(())
    }

    fn handle_need_entry(&mut self, plugin: &str, entry: EntryLine<'_>) -> Result<(), ShareError> {
        let name = join_segments(entry.key);
        if FORBIDDEN_NEED_KEYS.contains(&name.as_str()) {
            self.warn(ShareWarning::ForbiddenContent {
                line: entry.line,
                name,
            });
            return Ok(());
        }
        let [segment] = entry.key else {
            self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: name,
            });
            return Ok(());
        };
        let seen = self.seen_need_fields.entry(plugin.to_owned()).or_default();
        check_fresh(entry.line, &name, seen.insert(segment.text.clone()))?;
        let Some(need) = self.header.needs.get_mut(plugin) else {
            return Ok(());
        };
        match segment.text.as_str() {
            "version" => {
                let raw = expect_str(entry.line, "version", entry.value)?;
                need.version = VersionRange::parse(&raw).map_err(|message| {
                    ShareError::InvalidVersionRange {
                        line: entry.line,
                        range: raw,
                        message,
                    }
                })?;
                Ok(())
            }
            "settings" => {
                let version = entry
                    .value
                    .as_int()
                    .and_then(|v| u32::try_from(v).ok())
                    .filter(|&v| v >= 1)
                    .ok_or_else(|| ShareError::InvalidField {
                        line: entry.line,
                        field: "settings".into(),
                        expected: "a positive integer settings version",
                    })?;
                need.settings = version;
                Ok(())
            }
            _ => {
                self.warn(ShareWarning::UnknownKey {
                    line: entry.line,
                    key: name,
                });
                Ok(())
            }
        }
    }

    fn handle_theme_top(&mut self, entry: EntryLine<'_>) -> Result<(), ShareError> {
        if let [seg] = entry.key {
            if seg.text == "base" {
                check_fresh(entry.line, "base", self.theme.base.is_none())?;
                self.theme.base = Some(expect_str(entry.line, "base", entry.value)?);
                return Ok(());
            }
            if seg.text == "modes" {
                check_fresh(entry.line, "modes", self.theme.modes.is_none())?;
                let modes = entry
                    .value
                    .as_str()
                    .and_then(Modes::from_name)
                    .ok_or_else(|| ShareError::InvalidField {
                        line: entry.line,
                        field: "modes".into(),
                        expected: "\"light\", \"dark\" or \"light dark\"",
                    })?;
                self.theme.modes = Some(modes);
                return Ok(());
            }
        }
        self.handle_theme_token(None, entry)
    }

    fn handle_theme_token(
        &mut self,
        mode: Option<Mode>,
        entry: EntryLine<'_>,
    ) -> Result<(), ShareError> {
        if mode.is_some()
            && (about_field_name(entry.key).is_some()
                || matches!(entry.key, [seg] if matches!(seg.text.as_str(), "base" | "modes")))
        {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: join_segments(entry.key),
                expected: "before the first section",
            });
        }
        let name = join_segments(entry.key);
        if matches!(entry.key, [segment] if segment.quoted)
            && achart_draw::theme::is_plugin_token(&name)
        {
            return self.handle_plugin_token(mode, entry, name);
        }
        let Some(token) =
            resolve_theme_token(entry.line, &name, &mut self.theme.layer, &mut self.warnings)
        else {
            self.theme.layer.skip(&name);
            self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: name,
            });
            return Ok(());
        };
        let raw = theme_value_text(entry.line, &name, entry.value)?;
        let parsed = Value::parse_for(token.kind(), &raw).map_err(|error| {
            ShareError::InvalidThemeValue {
                line: entry.line,
                token: name.clone(),
                value: raw,
                error,
            }
        })?;
        if is_host_only_token(token) {
            self.warn(ShareWarning::HostOnlyToken {
                line: entry.line,
                token: token.name().into(),
            });
            return Ok(());
        }
        self.theme.layer.note_old_references(&parsed);
        let target = match mode {
            None => &mut self.theme.layer.values,
            Some(Mode::Light) => &mut self.theme.layer.light,
            Some(Mode::Dark) => &mut self.theme.layer.dark,
        };
        match target.entry(token) {
            Entry::Vacant(slot) => {
                slot.insert(parsed);
                Ok(())
            }
            Entry::Occupied(_) => Err(ShareError::DuplicateKey {
                line: entry.line,
                key: name,
            }),
        }
    }

    fn handle_plugin_token(
        &mut self,
        mode: Option<Mode>,
        entry: EntryLine<'_>,
        name: String,
    ) -> Result<(), ShareError> {
        let raw = theme_value_text(entry.line, &name, entry.value)?;
        let value = Value::parse(&raw).map_err(|error| ShareError::InvalidThemeValue {
            line: entry.line,
            token: name.clone(),
            value: raw,
            error,
        })?;
        self.theme.layer.note_old_references(&value);
        if self
            .plugin_values
            .insert((name.clone(), mode), value)
            .is_some()
        {
            return Err(ShareError::DuplicateKey {
                line: entry.line,
                key: name,
            });
        }
        Ok(())
    }

    fn handle_settings_entry(
        &mut self,
        plugin: &str,
        variant: Option<&DefaultsVariant>,
        entry: EntryLine<'_>,
    ) -> Result<(), ShareError> {
        let [seg] = entry.key else {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: join_segments(entry.key),
                expected: "a single setting name",
            });
        };
        let Some(setting) = entry.value.to_setting() else {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: seg.text.clone(),
                expected: "a bool, integer, float or string",
            });
        };
        let target = match self.kind {
            ShareKind::Preset => self.preset.as_mut().map(|p| &mut p.values),
            ShareKind::Defaults => {
                self.defaults
                    .plugins
                    .get_mut(plugin)
                    .and_then(|p| match variant {
                        None => Some(&mut p.values),
                        Some(variant) => p.variants.get_mut(variant),
                    })
            }
            ShareKind::Theme
            | ShareKind::Overlay
            | ShareKind::StudySet
            | ShareKind::Layout
            | ShareKind::Setup => None,
        };
        if let Some(settings) = target
            && !insert_setting_once(settings, &seg.text, setting)
        {
            return Err(ShareError::DuplicateKey {
                line: entry.line,
                key: seg.text.clone(),
            });
        }
        Ok(())
    }

    fn handle_study_entry(
        &mut self,
        name: &str,
        sub: StudySub,
        entry: EntryLine<'_>,
    ) -> Result<(), ShareError> {
        match sub {
            StudySub::Values => self.insert_study_value(name, entry),
            StudySub::Inputs => self.insert_study_input(name, entry),
            StudySub::Main => self.handle_study_main(name, entry),
        }
    }

    fn handle_study_main(&mut self, name: &str, entry: EntryLine<'_>) -> Result<(), ShareError> {
        match entry.key {
            [first, rest @ ..] if !first.quoted && first.text == "values" && !rest.is_empty() => {
                return self.insert_study_value(name, EntryLine { key: rest, ..entry });
            }
            [first, rest @ ..] if !first.quoted && first.text == "inputs" && !rest.is_empty() => {
                return self.insert_study_input(name, EntryLine { key: rest, ..entry });
            }
            _ => {}
        }
        let [seg] = entry.key else {
            self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: join_segments(entry.key),
            });
            return Ok(());
        };
        let seen = self.study_fields_seen.entry(name.to_owned()).or_default();
        match seg.text.as_str() {
            "plugin" | "preset" => {
                let field = seg.text.as_str();
                check_fresh(entry.line, field, seen.insert(field.into()))?;
                let id = expect_str(entry.line, field, entry.value)?;
                if !valid_id(&id) {
                    return Err(ShareError::InvalidPluginId {
                        line: entry.line,
                        id,
                    });
                }
                if let Some(node) = self.study_set.nodes.get_mut(name) {
                    if field == "plugin" {
                        node.plugin = id;
                    } else {
                        node.preset = Some(id);
                    }
                }
                Ok(())
            }
            _ => {
                self.warn(ShareWarning::UnknownKey {
                    line: entry.line,
                    key: seg.text.clone(),
                });
                Ok(())
            }
        }
    }

    fn insert_study_value(&mut self, name: &str, entry: EntryLine<'_>) -> Result<(), ShareError> {
        let [seg] = entry.key else {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: join_segments(entry.key),
                expected: "a single setting name",
            });
        };
        let Some(setting) = entry.value.to_setting() else {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: seg.text.clone(),
                expected: "a bool, integer, float or string",
            });
        };
        if let Some(node) = self.study_set.nodes.get_mut(name)
            && !insert_setting_once(&mut node.values, &seg.text, setting)
        {
            return Err(ShareError::DuplicateKey {
                line: entry.line,
                key: seg.text.clone(),
            });
        }
        Ok(())
    }

    fn insert_study_input(&mut self, name: &str, entry: EntryLine<'_>) -> Result<(), ShareError> {
        let [seg] = entry.key else {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: join_segments(entry.key),
                expected: "a non-negative input port index",
            });
        };
        let Some(port) = parse_port_index(&seg.text) else {
            return Err(ShareError::InvalidField {
                line: entry.line,
                field: seg.text.clone(),
                expected: "a non-negative input port index",
            });
        };
        let raw = expect_str(entry.line, &seg.text, entry.value)?;
        let parsed = parse_study_input(&raw).ok_or_else(|| ShareError::InvalidField {
            line: entry.line,
            field: seg.text.clone(),
            expected: "\"chart\", \"chart:<port>\", \"node:<name>\" or \"node:<name>:<port>\"",
        })?;
        if let Some(node) = self.study_set.nodes.get_mut(name) {
            check_fresh(entry.line, &seg.text, !node.inputs.contains_key(&port))?;
            node.inputs.insert(port, parsed);
        }
        Ok(())
    }

    fn handle_layout_entry(
        &mut self,
        window: &str,
        chart: Option<&str>,
        entry: EntryLine<'_>,
    ) -> Result<(), ShareError> {
        let [seg] = entry.key else {
            self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: join_segments(entry.key),
            });
            return Ok(());
        };
        let seen_key = (window.to_owned(), chart.map(ToOwned::to_owned));
        let fresh = self
            .layout_fields_seen
            .entry(seen_key)
            .or_default()
            .insert(seg.text.clone());
        match chart {
            None => self.set_window_field(window, &seg.text, fresh, entry),
            Some(ch) => self.set_chart_field(window, ch, fresh, entry),
        }
    }

    fn set_window_field(
        &mut self,
        window: &str,
        field: &str,
        fresh: bool,
        entry: EntryLine<'_>,
    ) -> Result<(), ShareError> {
        let Some(win) = self.layout.windows.get_mut(window) else {
            return Ok(());
        };
        match field {
            "direction" => {
                check_fresh(entry.line, field, fresh)?;
                let dir = entry
                    .value
                    .as_str()
                    .and_then(LayoutDirection::from_name)
                    .ok_or_else(|| ShareError::InvalidField {
                        line: entry.line,
                        field: field.into(),
                        expected: "\"left-to-right\" or \"top-to-bottom\"",
                    })?;
                win.direction = Some(dir);
            }
            "charts" => {
                check_fresh(entry.line, field, fresh)?;
                win.order = read_string_array(entry.line, field, entry.value)?;
            }
            "shares" => {
                check_fresh(entry.line, field, fresh)?;
                win.shares = read_f64_array(entry.line, field, entry.value)?;
            }
            _ => self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: field.into(),
            }),
        }
        Ok(())
    }

    fn set_chart_field(
        &mut self,
        window: &str,
        chart_name: &str,
        fresh: bool,
        entry: EntryLine<'_>,
    ) -> Result<(), ShareError> {
        let field = entry.key.first().map_or("", |seg| seg.text.as_str());
        let Some(ch) = self
            .layout
            .windows
            .get_mut(window)
            .and_then(|win| win.charts.get_mut(chart_name))
        else {
            return Ok(());
        };
        match field {
            "symbol" => {
                check_fresh(entry.line, field, fresh)?;
                ch.symbol = expect_str(entry.line, field, entry.value)?;
            }
            "timeframe" => {
                check_fresh(entry.line, field, fresh)?;
                ch.timeframe = expect_str(entry.line, field, entry.value)?;
            }
            "link" => {
                check_fresh(entry.line, field, fresh)?;
                ch.link = Some(expect_str(entry.line, field, entry.value)?);
            }
            _ => self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: field.into(),
            }),
        }
        Ok(())
    }

    fn handle_setup_entry(&mut self, entry: EntryLine<'_>) -> Result<(), ShareError> {
        let [seg] = entry.key else {
            self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: join_segments(entry.key),
            });
            return Ok(());
        };
        let field = seg.text.as_str();
        match field {
            "theme" | "layout" | "defaults" => {
                let fresh = self.setup_fields_seen.insert(field.into());
                check_fresh(entry.line, field, fresh)?;
                let path = read_relative_path(entry.line, field, entry.value)?;
                match field {
                    "theme" => self.setup.theme = Some(path),
                    "layout" => self.setup.layout = Some(path),
                    _ => self.setup.defaults = Some(path),
                }
            }
            "overlays" | "presets" | "study-sets" => {
                let fresh = self.setup_fields_seen.insert(field.into());
                check_fresh(entry.line, field, fresh)?;
                let paths = read_relative_path_array(entry.line, field, entry.value)?;
                match field {
                    "overlays" => self.setup.overlays = paths,
                    "presets" => self.setup.presets = paths,
                    _ => self.setup.study_sets = paths,
                }
            }
            _ => self.warn(ShareWarning::UnknownKey {
                line: entry.line,
                key: field.into(),
            }),
        }
        Ok(())
    }

    fn finish(mut self) -> Result<ReadShare, ShareError> {
        self.theme.layer.plugin_values = self.plugin_values.into();
        let body = match self.kind {
            ShareKind::Theme => {
                self.theme.layer.about = self.header.about.clone();
                self.theme.layer.trusted = false;
                ShareBody::Theme(self.theme)
            }
            ShareKind::Overlay => {
                self.theme.layer.about = self.header.about.clone();
                self.theme.layer.trusted = false;
                ShareBody::Overlay(self.theme)
            }
            ShareKind::Preset => {
                let preset = self.preset.ok_or_else(|| ShareError::MissingField {
                    section: "preset".into(),
                    field: "[settings.\"<plugin>\"]",
                })?;
                ShareBody::Preset(preset)
            }
            ShareKind::Defaults => ShareBody::Defaults(self.defaults),
            ShareKind::StudySet => {
                for (name, node) in &self.study_set.nodes {
                    if node.plugin.is_empty() {
                        return Err(ShareError::MissingField {
                            section: format!("node.\"{name}\""),
                            field: "plugin",
                        });
                    }
                }
                let _order = self.study_set.topological_order()?;
                ShareBody::StudySet(self.study_set)
            }
            ShareKind::Layout => ShareBody::Layout(self.layout),
            ShareKind::Setup => ShareBody::Setup(self.setup),
        };
        Ok(ReadShare {
            file: ShareFile {
                header: self.header,
                body,
            },
            warnings: self.warnings,
        })
    }
}

/// Parses `[settings."<id>"]` and optional symbol/timeframe variants in ADR 0062's required order.
fn parse_defaults_header(
    line: usize,
    segments: &[KeySegment],
    display: &str,
) -> Result<(String, Option<DefaultsVariant>), ShareError> {
    let Some(plugin) = segments.get(1) else {
        return Err(ShareError::InvalidField {
            line,
            field: display.into(),
            expected: "`[settings.\"<plugin-id>\"]`",
        });
    };
    if !valid_id(&plugin.text) {
        return Err(ShareError::InvalidPluginId {
            line,
            id: plugin.text.clone(),
        });
    }
    let rest = segments.get(2..).unwrap_or(&[]);
    let variant = match rest {
        [] => None,
        [kind, val] if !kind.quoted && kind.text == "symbol" && !val.text.is_empty() => {
            Some(DefaultsVariant::Symbol(val.text.clone()))
        }
        [kind, val] if !kind.quoted && kind.text == "timeframe" && !val.text.is_empty() => {
            Some(DefaultsVariant::Timeframe(val.text.clone()))
        }
        [k1, sym, k2, tf]
            if !k1.quoted
                && k1.text == "symbol"
                && !sym.text.is_empty()
                && !k2.quoted
                && k2.text == "timeframe"
                && !tf.text.is_empty() =>
        {
            Some(DefaultsVariant::Both {
                symbol: sym.text.clone(),
                timeframe: tf.text.clone(),
            })
        }
        _ => {
            return Err(ShareError::InvalidField {
                line,
                field: display.into(),
                expected: "`[settings.\"<id>\"]`, `.symbol.\"<sym>\"`, `.timeframe.\"<tf>\"` or `.symbol.\"<sym>\".timeframe.\"<tf>\"`",
            });
        }
    };
    Ok((plugin.text.clone(), variant))
}

fn parse_port_index(raw: &str) -> Option<usize> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse().ok()
}

fn parse_study_input(raw: &str) -> Option<StudyInput> {
    if raw == "chart" {
        return Some(StudyInput::Chart { port: 0 });
    }
    if let Some(port) = raw.strip_prefix("chart:") {
        let port = parse_port_index(port)?;
        return Some(StudyInput::Chart { port });
    }
    let rest = raw.strip_prefix("node:")?;
    let (name, port) = match rest.split_once(':') {
        Some((name, port)) => (name, parse_port_index(port)?),
        None => (rest, 0),
    };
    valid_id(name).then(|| StudyInput::Node {
        name: name.into(),
        port,
    })
}

fn resolve_theme_token(
    line: usize,
    name: &str,
    layer: &mut Layer,
    warnings: &mut Vec<ShareWarning>,
) -> Option<Token> {
    if let Some(token) = Token::from_name(name) {
        return Some(token);
    }
    let token = layer.read_name(name)?;
    if warnings.len() < MAX_SHARE_WARNINGS {
        warnings.push(ShareWarning::RenamedToken {
            line,
            old: name.into(),
            new: token.name().into(),
        });
    }
    Some(token)
}

fn theme_value_text(line: usize, name: &str, value: &TomlValue) -> Result<String, ShareError> {
    match value {
        TomlValue::Str(text) => Ok(text.clone()),
        TomlValue::Int(num) => Ok(num.to_string()),
        TomlValue::F64(num) if num.is_finite() => Ok(format_float(*num)),
        TomlValue::F64(_) | TomlValue::Bool(_) | TomlValue::Array(_) => {
            Err(ShareError::InvalidField {
                line,
                field: name.into(),
                expected: "a finite number or quoted theme value",
            })
        }
    }
}

fn read_relative_path(line: usize, field: &str, value: &TomlValue) -> Result<String, ShareError> {
    let text = expect_str(line, field, value)?;
    if !valid_relative_path(&text) {
        return Err(ShareError::InvalidPath { line, path: text });
    }
    Ok(text)
}

fn read_relative_path_array(
    line: usize,
    field: &str,
    value: &TomlValue,
) -> Result<Vec<String>, ShareError> {
    let items = read_string_array(line, field, value)?;
    for path in &items {
        if !valid_relative_path(path) {
            return Err(ShareError::InvalidPath {
                line,
                path: path.clone(),
            });
        }
    }
    Ok(items)
}

fn read_string_array(
    line: usize,
    field: &str,
    value: &TomlValue,
) -> Result<Vec<String>, ShareError> {
    let items = value.as_array().ok_or_else(|| ShareError::InvalidField {
        line,
        field: field.into(),
        expected: "an array of strings",
    })?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(expect_str(line, field, item)?);
    }
    Ok(out)
}

fn read_f64_array(line: usize, field: &str, value: &TomlValue) -> Result<Vec<f64>, ShareError> {
    let items = value.as_array().ok_or_else(|| ShareError::InvalidField {
        line,
        field: field.into(),
        expected: "an array of positive numbers",
    })?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let num = match item {
            TomlValue::F64(n) if n.is_finite() && *n > 0.0 => *n,
            TomlValue::Int(n) if *n > 0 => {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "layout split shares are ratios in f64"
                )]
                let ratio = *n as f64;
                ratio
            }
            TomlValue::F64(_)
            | TomlValue::Int(_)
            | TomlValue::Bool(_)
            | TomlValue::Str(_)
            | TomlValue::Array(_) => {
                return Err(ShareError::InvalidField {
                    line,
                    field: field.into(),
                    expected: "positive finite numbers",
                });
            }
        };
        out.push(num);
    }
    Ok(out)
}

fn expect_str(line: usize, field: &str, value: &TomlValue) -> Result<String, ShareError> {
    value
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or_else(|| ShareError::InvalidField {
            line,
            field: field.into(),
            expected: "a string",
        })
}

fn check_fresh(line: usize, field: &str, fresh: bool) -> Result<(), ShareError> {
    if fresh {
        Ok(())
    } else {
        Err(ShareError::DuplicateKey {
            line,
            key: field.into(),
        })
    }
}

/// If `key` is `about.<field>` (bare dotted or single `"about.<field>"`), returns `<field>`.
fn about_field_name(key: &[KeySegment]) -> Option<&str> {
    match key {
        [first, second] if !first.quoted && first.text == "about" => Some(&second.text),
        [only] => only.text.strip_prefix("about."),
        _ => None,
    }
}

fn is_forbidden_root(segments: &[KeySegment]) -> bool {
    segments
        .first()
        .is_some_and(|seg| FORBIDDEN_ROOTS.contains(&seg.text.as_str()))
}

fn join_segments(segments: &[KeySegment]) -> String {
    let mut out = String::new();
    for (index, seg) in segments.iter().enumerate() {
        if index > 0 {
            out.push('.');
        }
        out.push_str(&seg.text);
    }
    out
}
