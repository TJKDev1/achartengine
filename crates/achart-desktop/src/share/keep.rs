//! Which lines of an import preview the user keeps, and the share file that keeps only those
//! (#600, ADR 0062).
//!
//! An import applies a copy of the share file with the unticked lines taken out, through the same
//! code as a whole-file import: [`Keep::All`] takes nothing out.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use achart_abi::Settings;
use achart_draw::theme::{Mode, ThemeFile, Value};
use achart_workspace::share::{
    DefaultsShare, DefaultsVariant, LayoutShare, LayoutWindow, PresetShare, ShareBody, ShareFile,
    StudyInput, StudySetShare,
};

use super::folder::{NamedShare, ReadSetup};

/// One line of an import preview, which the user can untick.
///
/// A plugin's values on one settings layer are one line, so leaving a line out never leaves a
/// layer half-applied.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ImportLine {
    /// One plugin's values on one settings layer: a preset's values, a defaults file's values
    /// for every symbol and timeframe, or its values for one `variant`.
    Settings {
        /// Plugin id.
        plugin: String,
        /// The defaults variant, or `None` for a preset's values and for the defaults that apply
        /// to every variant.
        variant: Option<DefaultsVariant>,
    },
    /// One theme or overlay token.
    Token {
        /// The mode it sets, or `None` for both modes.
        mode: Option<Mode>,
        /// Token name, such as `color.up`.
        token: String,
    },
    /// One node a study set adds, with its own values.
    StudyNode {
        /// Node name in the study set.
        name: String,
    },
    /// One chart a layout adds.
    LayoutChart {
        /// Window key name.
        window: String,
        /// Chart key name.
        chart: String,
    },
}

impl ImportLine {
    pub(super) fn settings(plugin: &str, variant: Option<DefaultsVariant>) -> Self {
        Self::Settings {
            plugin: plugin.into(),
            variant,
        }
    }
}

impl fmt::Display for ImportLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Settings {
                plugin,
                variant: None,
            } => write!(f, "the values for `{plugin}`"),
            Self::Settings {
                plugin,
                variant: Some(variant),
            } => write!(f, "the values for `{plugin}` {}", variant_words(variant)),
            Self::Token { mode: None, token } => write!(f, "token `{token}`"),
            Self::Token {
                mode: Some(mode),
                token,
            } => write!(f, "token `{token}` in {} mode", mode.name()),
            Self::StudyNode { name } => write!(f, "study node `{name}`"),
            Self::LayoutChart { window, chart } => {
                write!(f, "chart `{chart}` in window `{window}`")
            }
        }
    }
}

/// A line that only works with another line of the same file: in format 1, a study node that
/// reads another node's output (ADR 0062).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineNeed {
    /// The line that depends on `needs`.
    pub line: ImportLine,
    /// The line it can't do without.
    pub needs: ImportLine,
}

/// Which preview lines of one share file an import applies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    /// Every line: the whole file.
    #[default]
    All,
    /// Only these lines. A line the file doesn't have is ignored.
    Lines(BTreeSet<ImportLine>),
}

impl Keep {
    /// Whether `line` is kept.
    #[must_use]
    pub fn keeps(&self, line: &ImportLine) -> bool {
        match self {
            Self::All => true,
            Self::Lines(lines) => lines.contains(line),
        }
    }
}

/// Which preview lines of each file in a setup folder an import applies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SetupKeep {
    /// Every line of every file.
    #[default]
    All,
    /// The kept lines of each file, keyed by the file's path in the setup. A file missing from the
    /// map keeps no lines.
    Files(BTreeMap<String, BTreeSet<ImportLine>>),
}

impl SetupKeep {
    /// The lines kept from the file at `path`.
    #[must_use]
    pub fn for_file(&self, path: &str) -> Keep {
        match self {
            Self::All => Keep::All,
            Self::Files(files) => Keep::Lines(files.get(path).cloned().unwrap_or_default()),
        }
    }
}

/// Result of keeping lines. The need is boxed because it holds three strings, and an unboxed
/// one makes `ShareImportError` too large to return (`clippy::result_large_err`).
pub(super) type KeepResult<T> = Result<T, Box<LineNeed>>;

/// Every line `file` would show in a preview, whether or not its plugin is installed, in file
/// order.
#[must_use]
pub(super) fn lines_of(file: &ShareFile) -> Vec<ImportLine> {
    match &file.body {
        ShareBody::Theme(theme) | ShareBody::Overlay(theme) => token_lines(theme),
        ShareBody::Preset(preset) if preset.values.is_empty() => Vec::new(),
        ShareBody::Preset(preset) => vec![ImportLine::settings(&preset.plugin, None)],
        ShareBody::Defaults(defaults) => defaults_lines(defaults),
        ShareBody::StudySet(set) => study_lines(set),
        ShareBody::Layout(layout) => layout_lines(layout),
        ShareBody::Setup(_) => Vec::new(),
    }
}

/// Every [`LineNeed`] in `file`.
#[must_use]
pub(super) fn line_needs_of(file: &ShareFile) -> Vec<LineNeed> {
    let ShareBody::StudySet(set) = &file.body else {
        return Vec::new();
    };
    let mut needs = Vec::new();
    for (name, node) in &set.nodes {
        for input in node.inputs.values() {
            let StudyInput::Node { name: upstream, .. } = input else {
                continue;
            };
            // An input naming a node the file lacks is the import's error to report, not a line
            // the user could tick.
            if !set.nodes.contains_key(upstream) {
                continue;
            }
            let need = LineNeed {
                line: ImportLine::StudyNode { name: name.clone() },
                needs: ImportLine::StudyNode {
                    name: upstream.clone(),
                },
            };
            // A node can read the same upstream node through several inputs.
            if !needs.contains(&need) {
                needs.push(need);
            }
        }
    }
    needs
}

/// A copy of `file` with only the lines `keep` keeps.
///
/// # Errors
///
/// The first [`LineNeed`] whose line is kept while the line it needs isn't. The import refuses it
/// so that it never applies less than the user ticked, as it would by dropping the dependent line
/// on its own.
pub(super) fn kept_file(file: &ShareFile, keep: &Keep) -> KeepResult<ShareFile> {
    if let Some(unmet) = line_needs_of(file)
        .into_iter()
        .find(|need| keep.keeps(&need.line) && !keep.keeps(&need.needs))
    {
        return Err(Box::new(unmet));
    }
    let mut kept = file.clone();
    match &mut kept.body {
        ShareBody::Theme(theme) | ShareBody::Overlay(theme) => retain_tokens(theme, keep),
        ShareBody::Preset(preset) => retain_preset(preset, keep),
        ShareBody::Defaults(defaults) => retain_defaults(defaults, keep),
        ShareBody::StudySet(set) => retain_study_nodes(set, keep),
        ShareBody::Layout(layout) => retain_charts(layout, keep),
        ShareBody::Setup(_) => {}
    }
    Ok(kept)
}

/// Whether `original` had lines and `kept` has none. Such a file is neither applied nor copied,
/// because an empty copy would replace the user's file of the same name.
#[must_use]
pub(super) fn left_empty(original: &ShareFile, kept: &ShareFile) -> bool {
    !lines_of(original).is_empty() && lines_of(kept).is_empty()
}

/// A copy of `setup` whose files keep only the lines `keep` keeps for them, without the files
/// left empty.
///
/// # Errors
///
/// The first unmet [`LineNeed`] in any file.
pub(super) fn kept_setup(setup: &ReadSetup, keep: &SetupKeep) -> KeepResult<ReadSetup> {
    let one = |named: &Option<NamedShare>| match named {
        Some(named) => kept_named(named, keep),
        None => Ok(None),
    };
    Ok(ReadSetup {
        header: setup.header.clone(),
        theme: one(&setup.theme)?,
        overlays: kept_named_all(&setup.overlays, keep)?,
        layout: one(&setup.layout)?,
        defaults: one(&setup.defaults)?,
        presets: kept_named_all(&setup.presets, keep)?,
        study_sets: kept_named_all(&setup.study_sets, keep)?,
        warnings: setup.warnings.clone(),
    })
}

/// `named` with only its kept lines, or `None` when keeping lines leaves it empty.
fn kept_named(named: &NamedShare, keep: &SetupKeep) -> KeepResult<Option<NamedShare>> {
    let file = kept_file(&named.file, &keep.for_file(&named.path))?;
    if left_empty(&named.file, &file) {
        return Ok(None);
    }
    Ok(Some(NamedShare {
        path: named.path.clone(),
        name: named.name.clone(),
        file,
    }))
}

fn kept_named_all(files: &[NamedShare], keep: &SetupKeep) -> KeepResult<Vec<NamedShare>> {
    let mut kept = Vec::new();
    for named in files {
        kept.extend(kept_named(named, keep)?);
    }
    Ok(kept)
}

fn variant_words(variant: &DefaultsVariant) -> String {
    match variant {
        DefaultsVariant::Timeframe(timeframe) => format!("at {timeframe}"),
        DefaultsVariant::Symbol(symbol) => format!("for {symbol}"),
        DefaultsVariant::Both { symbol, timeframe } => format!("for {symbol} at {timeframe}"),
    }
}

/// Engine and plugin overrides in the order the share file writes them.
pub(super) fn theme_values(
    theme: &ThemeFile,
) -> impl Iterator<Item = (Option<Mode>, &str, &Value)> {
    let layer = &theme.layer;
    [
        (None, &layer.values),
        (Some(Mode::Light), &layer.light),
        (Some(Mode::Dark), &layer.dark),
    ]
    .into_iter()
    .flat_map(move |(mode, values)| {
        let engine = values
            .iter()
            .map(move |(token, value)| (mode, token.name(), value));
        let plugins = layer
            .plugin_values
            .iter()
            .filter_map(move |((name, section), value)| {
                (*section == mode).then_some((mode, name.as_str(), value))
            });
        engine.chain(plugins)
    })
}

fn token_line(mode: Option<Mode>, token: &str) -> ImportLine {
    ImportLine::Token {
        mode,
        token: token.into(),
    }
}

fn token_lines(theme: &ThemeFile) -> Vec<ImportLine> {
    theme_values(theme)
        .map(|(mode, name, _)| token_line(mode, name))
        .collect()
}

fn retain_tokens(theme: &mut ThemeFile, keep: &Keep) {
    let layer = &mut theme.layer;
    for (mode, map) in [
        (None, &mut layer.values),
        (Some(Mode::Light), &mut layer.light),
        (Some(Mode::Dark), &mut layer.dark),
    ] {
        map.retain(|&token, _| keep.keeps(&token_line(mode, token.name())));
    }
    layer
        .plugin_values
        .retain(|(name, mode), _| keep.keeps(&token_line(*mode, name)));
}

fn retain_preset(preset: &mut PresetShare, keep: &Keep) {
    if !keep.keeps(&ImportLine::settings(&preset.plugin, None)) {
        preset.values = Settings::new();
    }
}

fn defaults_lines(defaults: &DefaultsShare) -> Vec<ImportLine> {
    let mut lines = Vec::new();
    for (plugin, entry) in &defaults.plugins {
        if !entry.values.is_empty() {
            lines.push(ImportLine::settings(plugin, None));
        }
        for variant in entry.variants.keys() {
            lines.push(ImportLine::settings(plugin, Some(variant.clone())));
        }
    }
    lines
}

fn retain_defaults(defaults: &mut DefaultsShare, keep: &Keep) {
    for (plugin, entry) in &mut defaults.plugins {
        if !keep.keeps(&ImportLine::settings(plugin, None)) {
            entry.values = Settings::new();
        }
        entry
            .variants
            .retain(|variant, _| keep.keeps(&ImportLine::settings(plugin, Some(variant.clone()))));
    }
    defaults
        .plugins
        .retain(|_, entry| !entry.values.is_empty() || !entry.variants.is_empty());
}

fn study_lines(set: &StudySetShare) -> Vec<ImportLine> {
    set.nodes
        .keys()
        .map(|name| ImportLine::StudyNode { name: name.clone() })
        .collect()
}

fn retain_study_nodes(set: &mut StudySetShare, keep: &Keep) {
    set.nodes
        .retain(|name, _| keep.keeps(&ImportLine::StudyNode { name: name.clone() }));
}

fn layout_lines(layout: &LayoutShare) -> Vec<ImportLine> {
    layout
        .windows
        .iter()
        .flat_map(|(window, entry)| {
            entry.charts.keys().map(|chart| ImportLine::LayoutChart {
                window: window.clone(),
                chart: chart.clone(),
            })
        })
        .collect()
}

/// Drops the charts left out and any window that loses all its charts; a window that had none
/// stays. Also trims each window's order and shares to the charts left.
fn retain_charts(layout: &mut LayoutShare, keep: &Keep) {
    layout.windows.retain(|window, entry| {
        let had_charts = !entry.charts.is_empty();
        entry.charts.retain(|chart, _| {
            keep.keeps(&ImportLine::LayoutChart {
                window: window.clone(),
                chart: chart.clone(),
            })
        });
        retain_order(entry);
        !had_charts || !entry.charts.is_empty()
    });
}

/// Drops the charts left out from a window's display order, and their size shares when the
/// shares match the order one to one. Shares that don't match the order aren't tied to a chart,
/// so they stay as the file wrote them.
fn retain_order(window: &mut LayoutWindow) {
    let order = std::mem::take(&mut window.order);
    if window.shares.len() == order.len() {
        let shares = std::mem::take(&mut window.shares);
        for (chart, share) in order.into_iter().zip(shares) {
            if window.charts.contains_key(&chart) {
                window.order.push(chart);
                window.shares.push(share);
            }
        }
    } else {
        window.order = order
            .into_iter()
            .filter(|chart| window.charts.contains_key(chart))
            .collect();
    }
}
