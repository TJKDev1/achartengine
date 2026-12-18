//! Share files: themes, overlays, presets, defaults, study sets, layouts and setups (ADR 0062).
//!
//! Every share item except a setup folder is a single UTF-8 file in the TOML dialect of
//! [`crate::toml`], bounded at [`MAX_SHARE_BYTES`] (1 MiB). A setup is a folder whose `about.toml`
//! header names relative paths to its theme, overlays, layout, defaults, presets and study sets.
//!
//! Shared files are data only: they carry no plugin modules, no grants, permissions, secrets,
//! `user-hosts`, broker arming or keybindings. Unknown names in format 1 are skipped and reported
//! as [`ShareWarning`]s, while unknown formats or kinds are refused with a [`ShareError`].

mod read;
mod write;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use achart_abi::services::VersionRange;
use achart_abi::settings_schema::SettingsSchema;
use achart_abi::{Setting, Settings};
use achart_draw::theme::{About, ThemeFile, Token, ValueError};

/// Share file format version read and written by this crate.
pub const SHARE_FORMAT_VERSION: u32 = 1;

/// Maximum size in bytes of a single share file: 1 MiB (ADR 0062).
pub const MAX_SHARE_BYTES: usize = 1_048_576;

/// Maximum warnings recorded for a single share file, preventing warning floods on crafted input.
pub const MAX_SHARE_WARNINGS: usize = 256;

/// What kind of item a [`ShareFile`] holds (`about.kind` in ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ShareKind {
    /// A full theme (`about.kind = "theme"`, or omitted).
    Theme,
    /// A theme overlay (`about.kind = "overlay"`).
    Overlay,
    /// One plugin's settings preset (`about.kind = "preset"`).
    Preset,
    /// One or more plugins' default settings and variants (`about.kind = "defaults"`).
    Defaults,
    /// Nodes to add to a chart with wiring and optional presets (`about.kind = "study-set"`).
    StudySet,
    /// Windows and chart layouts with each chart's symbol and timeframe (`about.kind = "layout"`).
    Layout,
    /// A setup folder's `about.toml` manifest (`about.kind = "setup"`).
    Setup,
}

impl ShareKind {
    /// All share file kinds.
    pub const ALL: [Self; 7] = [
        Self::Theme,
        Self::Overlay,
        Self::Preset,
        Self::Defaults,
        Self::StudySet,
        Self::Layout,
        Self::Setup,
    ];

    /// The `about.kind` value written in share files.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Overlay => "overlay",
            Self::Preset => "preset",
            Self::Defaults => "defaults",
            Self::StudySet => "study-set",
            Self::Layout => "layout",
            Self::Setup => "setup",
        }
    }

    /// Parses an `about.kind` value.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }
}

impl fmt::Display for ShareKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One `[needs."<plugin-id>"]` requirement in a share file header (ADR 0046, ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginNeed {
    /// Accepted plugin versions, in Cargo's range syntax (ADR 0046).
    pub version: VersionRange,
    /// Settings schema version the file's values were written for (at least 1).
    pub settings: u32,
}

impl PluginNeed {
    /// Creates a plugin requirement for `version` at settings schema version `settings`.
    #[must_use]
    pub const fn new(version: VersionRange, settings: u32) -> Self {
        Self { version, settings }
    }
}

/// Header common to every share file: format version, `about.*` metadata and `[needs.*]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareHeader {
    /// Format version (`about.format`), currently [`SHARE_FORMAT_VERSION`].
    pub format: u32,
    /// Authoring metadata (`about.name`, `author`, `version`, `description`, `license`).
    pub about: About,
    /// Plugins this file depends on, keyed by plugin id.
    pub needs: BTreeMap<String, PluginNeed>,
}

impl Default for ShareHeader {
    fn default() -> Self {
        Self::new()
    }
}

impl ShareHeader {
    /// Empty format-1 header with no metadata and no plugin requirements.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            format: SHARE_FORMAT_VERSION,
            about: About {
                name: None,
                author: None,
                version: None,
                description: None,
                license: None,
            },
            needs: BTreeMap::new(),
        }
    }
}

/// One parsed or constructed share file (ADR 0062).
#[derive(Clone, Debug, PartialEq)]
pub struct ShareFile {
    /// Common header metadata and plugin version requirements.
    pub header: ShareHeader,
    /// Kind-specific content.
    pub body: ShareBody,
}

/// Kind-specific body of a [`ShareFile`].
#[derive(Clone, Debug, PartialEq)]
pub enum ShareBody {
    /// Full theme body; its [`Layer::trusted`](achart_draw::theme::Layer::trusted) is always
    /// `false`.
    Theme(ThemeFile),
    /// Theme overlay body; its [`Layer::trusted`](achart_draw::theme::Layer::trusted) is always
    /// `false`.
    Overlay(ThemeFile),
    /// One plugin's preset values.
    Preset(PresetShare),
    /// Multiple plugins' default settings and variants.
    Defaults(DefaultsShare),
    /// Nodes and wiring to add to a chart.
    StudySet(StudySetShare),
    /// Windows and chart layouts with each chart's symbol and timeframe.
    Layout(LayoutShare),
    /// Setup folder manifest naming relative share file paths.
    Setup(SetupShare),
}

/// One plugin's preset values (`about.kind = "preset"`).
#[derive(Clone, Debug, PartialEq)]
pub struct PresetShare {
    /// The plugin id.
    pub plugin: String,
    /// Settings values in `[settings."<plugin>"]`.
    pub values: Settings,
}

/// Symbol or timeframe variant for a plugin's defaults (ADR 0062).
///
/// Ordering matches the desktop host's stack precedence: timeframe, then symbol, then both.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DefaultsVariant {
    /// One timeframe (`[settings."<id>".timeframe."<timeframe>"]`).
    Timeframe(String),
    /// One symbol (`[settings."<id>".symbol."<symbol>"]`).
    Symbol(String),
    /// One symbol and timeframe (`[settings."<id>".symbol."<symbol>".timeframe."<timeframe>"]`).
    Both {
        /// The symbol.
        symbol: String,
        /// The timeframe.
        timeframe: String,
    },
}

/// One plugin's defaults and variants inside a [`DefaultsShare`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginDefaults {
    /// Values for every symbol and timeframe (`[settings."<id>"]`).
    pub values: Settings,
    /// Values scoped to a timeframe, symbol or both.
    pub variants: BTreeMap<DefaultsVariant, Settings>,
}

/// Defaults for one or more plugins (`about.kind = "defaults"`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DefaultsShare {
    /// Each plugin's defaults, keyed by plugin id.
    pub plugins: BTreeMap<String, PluginDefaults>,
}

/// Source feeding one input port of a [`StudyNode`] (ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StudyInput {
    /// Output port of the target chart's data source (`"chart"` or `"chart:<port>"`).
    Chart {
        /// Output port index on the chart's source node (0 by default).
        port: usize,
    },
    /// Output port of another node in the same study set (`"node:<name>"` or
    /// `"node:<name>:<port>"`).
    Node {
        /// Name of the upstream node in [`StudySetShare::nodes`].
        name: String,
        /// Output port index on that node (0 by default).
        port: usize,
    },
}

/// One node declared in a [`StudySetShare`].
#[derive(Clone, Debug, PartialEq)]
pub struct StudyNode {
    /// Plugin id that runs this node.
    pub plugin: String,
    /// Optional preset name the node follows.
    pub preset: Option<String>,
    /// Own settings values for this node.
    pub values: Settings,
    /// Input wiring by input port index.
    pub inputs: BTreeMap<usize, StudyInput>,
}

/// Nodes to add to a chart (`about.kind = "study-set"`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StudySetShare {
    /// Nodes keyed by their identifier in the set.
    pub nodes: BTreeMap<String, StudyNode>,
}

impl StudySetShare {
    /// Returns node names in deterministic topological order so every upstream node comes before
    /// any node that reads from it.
    ///
    /// # Errors
    ///
    /// [`ShareError::UnknownStudyNode`] if an input names a node absent from [`nodes`](Self::nodes),
    /// or [`ShareError::StudySetCycle`] if the wiring contains a cycle.
    pub fn topological_order(&self) -> Result<Vec<&str>, ShareError> {
        let (mut indegree, dependents) = self.build_dependency_graph()?;
        let mut ready: BTreeSet<&str> = indegree
            .iter()
            .filter_map(|(&name, &count)| (count == 0).then_some(name))
            .collect();
        let mut order = Vec::with_capacity(self.nodes.len());
        while let Some(name) = ready.pop_first() {
            order.push(name);
            release_dependents(name, &dependents, &mut indegree, &mut ready);
        }
        if order.len() != self.nodes.len() {
            let cycle_node = indegree
                .into_iter()
                .find_map(|(name, count)| (count > 0).then_some(name))
                .unwrap_or_default();
            return Err(ShareError::StudySetCycle {
                node: cycle_node.into(),
            });
        }
        Ok(order)
    }

    fn build_dependency_graph(&self) -> Result<DependencyGraph<'_>, ShareError> {
        let mut indegree: BTreeMap<&str, usize> =
            self.nodes.keys().map(|name| (name.as_str(), 0)).collect();
        let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (name, node) in &self.nodes {
            for target in node.node_inputs() {
                if !self.nodes.contains_key(target) {
                    return Err(ShareError::UnknownStudyNode {
                        node: name.clone(),
                        target: target.into(),
                    });
                }
                if let Some(count) = indegree.get_mut(name.as_str()) {
                    *count += 1;
                }
                dependents.entry(target).or_default().push(name.as_str());
            }
        }
        Ok((indegree, dependents))
    }
}

type DependencyGraph<'a> = (BTreeMap<&'a str, usize>, BTreeMap<&'a str, Vec<&'a str>>);

impl StudyNode {
    fn node_inputs(&self) -> impl Iterator<Item = &str> {
        self.inputs.values().filter_map(|input| match input {
            StudyInput::Node { name, .. } => Some(name.as_str()),
            StudyInput::Chart { .. } => None,
        })
    }
}

fn release_dependents<'a>(
    name: &'a str,
    dependents: &BTreeMap<&'a str, Vec<&'a str>>,
    indegree: &mut BTreeMap<&'a str, usize>,
    ready: &mut BTreeSet<&'a str>,
) {
    let Some(children) = dependents.get(name) else {
        return;
    };
    for &child in children {
        let Some(count) = indegree.get_mut(child) else {
            continue;
        };
        if let Some(next) = count.checked_sub(1) {
            *count = next;
            if next == 0 {
                ready.insert(child);
            }
        }
    }
}

/// Split direction of a window in a [`LayoutShare`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LayoutDirection {
    /// Charts placed side by side.
    LeftToRight,
    /// Charts stacked vertically.
    TopToBottom,
}

impl LayoutDirection {
    /// Text spelling written in layout share files.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LeftToRight => "left-to-right",
            Self::TopToBottom => "top-to-bottom",
        }
    }

    /// Parses a split direction name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "left-to-right" => Some(Self::LeftToRight),
            "top-to-bottom" => Some(Self::TopToBottom),
            _ => None,
        }
    }
}

/// One chart inside a [`LayoutWindow`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayoutChart {
    /// Chart symbol, such as `BTCUSDT`.
    pub symbol: String,
    /// Chart timeframe, such as `1h`.
    pub timeframe: String,
    /// Optional link group name.
    pub link: Option<String>,
}

/// One window inside a [`LayoutShare`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutWindow {
    /// Split direction when the window shows more than one chart.
    pub direction: Option<LayoutDirection>,
    /// Display order of charts in the window, if specified.
    pub order: Vec<String>,
    /// Optional relative size shares matching [`order`](Self::order).
    pub shares: Vec<f64>,
    /// Charts in the window, keyed by chart name.
    pub charts: BTreeMap<String, LayoutChart>,
}

/// Windows and chart layouts (`about.kind = "layout"`, ADR 0062; shell state is left to #299).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutShare {
    /// Windows keyed by window name.
    pub windows: BTreeMap<String, LayoutWindow>,
}

/// Relative paths named in a setup folder's `about.toml` (`about.kind = "setup"`, ADR 0062).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupShare {
    /// Relative path to the setup's theme file.
    pub theme: Option<String>,
    /// Relative paths to overlay files, lowest first.
    pub overlays: Vec<String>,
    /// Relative path to the setup's layout file.
    pub layout: Option<String>,
    /// Relative path to the setup's defaults file.
    pub defaults: Option<String>,
    /// Relative paths to preset files included in the setup.
    pub presets: Vec<String>,
    /// Relative paths to study-set files included in the setup.
    pub study_sets: Vec<String>,
}

/// A local setting omitted from a share file (ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrippedLocal {
    /// Plugin id whose schema marked the field local.
    pub plugin: String,
    /// Field name that was removed.
    pub field: String,
}

/// Result of parsing a share file: the parsed file plus any non-fatal warnings.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadShare {
    /// The parsed share file.
    pub file: ShareFile,
    /// Unknown keys/sections, skipped tokens or stripped forbidden content.
    pub warnings: Vec<ShareWarning>,
}

/// Non-fatal diagnostic reported while reading a share file (ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareWarning {
    /// A key not recognized by format 1 was skipped.
    UnknownKey {
        /// 1-based line number.
        line: usize,
        /// The skipped key.
        key: String,
    },
    /// A section not recognized by format 1 was skipped.
    UnknownSection {
        /// 1-based line number.
        line: usize,
        /// The skipped section header.
        section: String,
    },
    /// Forbidden trust, execution or keybinding content was ignored.
    ForbiddenContent {
        /// 1-based line number.
        line: usize,
        /// The ignored section or key name.
        name: String,
    },
    /// A shared theme or overlay attempted to set a host-only token (`color.live` or
    /// `color.paper`), which was dropped because shared themes are never trusted layers.
    HostOnlyToken {
        /// 1-based line number.
        line: usize,
        /// The host-only token name.
        token: String,
    },
    /// A theme or overlay used an older token name that was mapped to its current name.
    RenamedToken {
        /// 1-based line number.
        line: usize,
        /// The old token name.
        old: String,
        /// The current token name.
        new: String,
    },
}

impl fmt::Display for ShareWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey { line, key } => write!(f, "line {line}: skipped unknown key `{key}`"),
            Self::UnknownSection { line, section } => {
                write!(f, "line {line}: skipped unknown section `[{section}]`")
            }
            Self::ForbiddenContent { line, name } => {
                write!(f, "line {line}: ignored forbidden share entry `{name}`")
            }
            Self::HostOnlyToken { line, token } => write!(
                f,
                "line {line}: ignored host-only token `{token}` in untrusted shared theme"
            ),
            Self::RenamedToken { line, old, new } => {
                write!(f, "line {line}: token `{old}` was renamed to `{new}`")
            }
        }
    }
}

/// Why a share file could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareError {
    /// File exceeds [`MAX_SHARE_BYTES`] (1 MiB).
    TooLarge {
        /// Actual byte length.
        len: usize,
    },
    /// File contains invalid UTF-8 on `line`.
    NotUtf8 {
        /// 1-based line number.
        line: usize,
    },
    /// Line is not valid syntax in the TOML dialect.
    Syntax {
        /// 1-based line number.
        line: usize,
    },
    /// `about.format` is not [`SHARE_FORMAT_VERSION`].
    UnsupportedFormat {
        /// 1-based line number.
        line: usize,
        /// Format version found in the file.
        format: i64,
    },
    /// `about.kind` is not one of the known [`ShareKind`] values.
    UnknownKind {
        /// 1-based line number.
        line: usize,
        /// The unknown kind string.
        kind: String,
    },
    /// Key was set more than once in the same section.
    DuplicateKey {
        /// 1-based line number.
        line: usize,
        /// The repeated key.
        key: String,
    },
    /// Section header appeared more than once.
    DuplicateSection {
        /// 1-based line number.
        line: usize,
        /// The repeated section header.
        section: String,
    },
    /// Known field has the wrong value type or invalid value.
    InvalidField {
        /// 1-based line number.
        line: usize,
        /// The field name.
        field: String,
        /// What the field requires.
        expected: &'static str,
    },
    /// Plugin or node identifier violates [`valid_id`](achart_abi::manifest::valid_id).
    InvalidPluginId {
        /// 1-based line number.
        line: usize,
        /// The invalid identifier.
        id: String,
    },
    /// Version range in `[needs."<id>"]` does not parse under ADR 0046 rules.
    InvalidVersionRange {
        /// 1-based line number.
        line: usize,
        /// The raw range text.
        range: String,
        /// Why it failed to parse.
        message: &'static str,
    },
    /// Theme token value failed to parse.
    InvalidThemeValue {
        /// 1-based line number.
        line: usize,
        /// The token name.
        token: String,
        /// The raw value text.
        value: String,
        /// Why it failed to parse.
        error: ValueError,
    },
    /// Path in a setup manifest escapes the setup root or is not strictly relative.
    InvalidPath {
        /// 1-based line number.
        line: usize,
        /// The rejected path string.
        path: String,
    },
    /// Required section or field is absent.
    MissingField {
        /// Section or item missing the field.
        section: String,
        /// Missing field name.
        field: &'static str,
    },
    /// Preset file declares settings for more than one plugin.
    MultiplePluginsInPreset {
        /// 1-based line number of the second plugin section.
        line: usize,
        /// First plugin id.
        first: String,
        /// Second plugin id.
        second: String,
    },
    /// Study-set node input refers to a node not declared in the set.
    UnknownStudyNode {
        /// Declaring node name.
        node: String,
        /// Missing target node name.
        target: String,
    },
    /// Study-set node wiring contains a cycle.
    StudySetCycle {
        /// One node participating in the cycle.
        node: String,
    },
}

impl fmt::Display for ShareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { len } => write!(
                f,
                "share file is {len} bytes, over the {MAX_SHARE_BYTES}-byte limit"
            ),
            Self::NotUtf8 { line } => write!(f, "line {line}: not valid UTF-8"),
            Self::Syntax { line } => write!(f, "line {line}: invalid TOML syntax"),
            Self::UnsupportedFormat { line, format } => write!(
                f,
                "line {line}: unsupported share format {format} (expected {SHARE_FORMAT_VERSION})"
            ),
            Self::UnknownKind { line, kind } => {
                write!(f, "line {line}: unknown share kind `{kind}`")
            }
            Self::DuplicateKey { line, key } => write!(f, "line {line}: duplicate key `{key}`"),
            Self::DuplicateSection { line, section } => {
                write!(f, "line {line}: duplicate section `[{section}]`")
            }
            Self::InvalidField {
                line,
                field,
                expected,
            } => write!(f, "line {line}: `{field}` must be {expected}"),
            Self::InvalidPluginId { line, id } => {
                write!(f, "line {line}: `{id}` isn't a valid id")
            }
            Self::InvalidVersionRange {
                line,
                range,
                message,
            } => write!(f, "line {line}: invalid version range `{range}`: {message}"),
            Self::InvalidThemeValue {
                line,
                token,
                value,
                error,
            } => write!(f, "line {line}: `{token}` value `{value}`: {error}"),
            Self::InvalidPath { line, path } => {
                write!(f, "line {line}: `{path}` isn't a safe relative path")
            }
            Self::MissingField { section, field } => {
                write!(f, "`{section}` is missing required field `{field}`")
            }
            Self::MultiplePluginsInPreset {
                line,
                first,
                second,
            } => write!(
                f,
                "line {line}: preset already holds `{first}` and can't also hold `{second}`"
            ),
            Self::UnknownStudyNode { node, target } => {
                write!(f, "study node `{node}` reads from unknown node `{target}`")
            }
            Self::StudySetCycle { node } => {
                write!(f, "study set wiring has a cycle through `{node}`")
            }
        }
    }
}

impl core::error::Error for ShareError {}

impl ShareFile {
    /// Parses a share file from UTF-8 `bytes`, using `name` as the layer name for theme and
    /// overlay files.
    ///
    /// # Errors
    ///
    /// A [`ShareError`] if `bytes` exceeds [`MAX_SHARE_BYTES`], isn't UTF-8, has invalid syntax,
    /// names an unknown format or kind, or breaks a structural rule of its kind.
    pub fn from_bytes(name: &str, bytes: &[u8]) -> Result<ReadShare, ShareError> {
        read::parse(name, bytes)
    }

    /// Parses a share file from `text`, using `name` as the layer name for theme and overlay
    /// files.
    ///
    /// # Errors
    ///
    /// As [`from_bytes`](Self::from_bytes).
    pub fn parse(name: &str, text: &str) -> Result<ReadShare, ShareError> {
        read::parse(name, text.as_bytes())
    }

    /// The kind of this share file.
    #[must_use]
    pub const fn kind(&self) -> ShareKind {
        match &self.body {
            ShareBody::Theme(_) => ShareKind::Theme,
            ShareBody::Overlay(_) => ShareKind::Overlay,
            ShareBody::Preset(_) => ShareKind::Preset,
            ShareBody::Defaults(_) => ShareKind::Defaults,
            ShareBody::StudySet(_) => ShareKind::StudySet,
            ShareBody::Layout(_) => ShareKind::Layout,
            ShareBody::Setup(_) => ShareKind::Setup,
        }
    }

    /// Serializes this share file deterministically in format 1 TOML dialect.
    ///
    /// Keys and sections are written in sorted `BTreeMap` order. Host-only tokens are omitted from
    /// themes and overlays.
    #[must_use]
    pub fn to_toml(&self) -> String {
        write::share(self)
    }

    /// Removes every setting marked [`Field::local`](achart_abi::settings_schema::Field::local)
    /// according to `schema_for`, returning each removed `(plugin, field)` pair.
    pub fn strip_local<'a>(
        &mut self,
        schema_for: impl Fn(&str) -> Option<&'a SettingsSchema>,
    ) -> Vec<StrippedLocal> {
        let mut removed = Vec::new();
        match &mut self.body {
            ShareBody::Preset(preset) => {
                strip_plugin_settings(
                    &schema_for,
                    &preset.plugin,
                    &mut preset.values,
                    &mut removed,
                );
            }
            ShareBody::Defaults(defaults) => {
                strip_defaults_local(&schema_for, defaults, &mut removed);
            }
            ShareBody::StudySet(set) => {
                for node in set.nodes.values_mut() {
                    strip_plugin_settings(
                        &schema_for,
                        &node.plugin,
                        &mut node.values,
                        &mut removed,
                    );
                }
            }
            ShareBody::Theme(_)
            | ShareBody::Overlay(_)
            | ShareBody::Layout(_)
            | ShareBody::Setup(_) => {}
        }
        removed
    }

    /// Ensures any theme or overlay body is untrusted and removes host-only tokens (`color.live`,
    /// `color.paper`), returning the removed tokens.
    pub fn strip_host_only_tokens(&mut self) -> Vec<Token> {
        let theme = match &mut self.body {
            ShareBody::Theme(theme) | ShareBody::Overlay(theme) => theme,
            ShareBody::Preset(_)
            | ShareBody::Defaults(_)
            | ShareBody::StudySet(_)
            | ShareBody::Layout(_)
            | ShareBody::Setup(_) => return Vec::new(),
        };
        theme.layer.trusted = false;
        let mut removed = Vec::new();
        for map in [
            &mut theme.layer.values,
            &mut theme.layer.light,
            &mut theme.layer.dark,
        ] {
            let host_only: Vec<Token> = map
                .keys()
                .copied()
                .filter(|&token| is_host_only_token(token))
                .collect();
            for token in host_only {
                map.remove(&token);
                if !removed.contains(&token) {
                    removed.push(token);
                }
            }
        }
        removed
    }
}

/// Returns `values` without fields marked `local` in `schema`, along with the names removed.
#[must_use]
pub fn strip_local_settings(schema: &SettingsSchema, values: &Settings) -> (Settings, Vec<String>) {
    let mut kept = Settings::new();
    let mut stripped = Vec::new();
    for (name, value) in values.iter() {
        let is_local = schema.field(name).is_some_and(|field| field.local);
        if is_local {
            stripped.push(name.into());
        } else {
            kept = kept.with(name, value.clone());
        }
    }
    (kept, stripped)
}

/// Whether `path` is a strict relative path safe inside a setup folder: non-empty, `/`-separated,
/// no leading or trailing `/`, no `\`, `:`, control characters, empty segments, `.` or `..`, and
/// no segment ending in `.`.
#[must_use]
pub fn valid_relative_path(path: &str) -> bool {
    if path.is_empty()
        || path.contains('\\')
        || path.contains(':')
        || path.chars().any(char::is_control)
    {
        return false;
    }
    path.split('/').all(|segment| {
        !segment.is_empty() && segment != "." && segment != ".." && !segment.ends_with('.')
    })
}

/// Whether `token` is a host-only theme token (`color.live` or `color.paper`, ADR 0061).
pub(crate) const fn is_host_only_token(token: Token) -> bool {
    match token {
        Token::Color(color) => color.is_host_only(),
        Token::Length(_)
        | Token::Motion(_)
        | Token::Knob(_)
        | Token::Font(_)
        | Token::Weight(_)
        | Token::Dash(_) => false,
    }
}

fn strip_plugin_settings<'a>(
    schema_for: &impl Fn(&str) -> Option<&'a SettingsSchema>,
    plugin: &str,
    values: &mut Settings,
    removed: &mut Vec<StrippedLocal>,
) {
    let Some(schema) = schema_for(plugin) else {
        return;
    };
    let (kept, stripped) = strip_local_settings(schema, values);
    *values = kept;
    push_stripped(removed, plugin, stripped);
}

fn strip_defaults_local<'a>(
    schema_for: &impl Fn(&str) -> Option<&'a SettingsSchema>,
    defaults: &mut DefaultsShare,
    removed: &mut Vec<StrippedLocal>,
) {
    for (plugin, entry) in &mut defaults.plugins {
        strip_plugin_settings(schema_for, plugin, &mut entry.values, removed);
        for values in entry.variants.values_mut() {
            strip_plugin_settings(schema_for, plugin, values, removed);
        }
    }
}

fn push_stripped(out: &mut Vec<StrippedLocal>, plugin: &str, fields: Vec<String>) {
    for field in fields {
        out.push(StrippedLocal {
            plugin: plugin.into(),
            field,
        });
    }
}

/// Inserts `(name, value)` into `settings`, returning `false` if `name` is already present.
pub(crate) fn insert_setting_once(settings: &mut Settings, name: &str, value: Setting) -> bool {
    if settings.get(name).is_some() {
        return false;
    }
    *settings = core::mem::take(settings).with(name, value);
    true
}

#[cfg(test)]
mod tests;
