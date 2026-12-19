//! Which lines of an import preview the user keeps, and the share file that keeps only those
//! (#600, ADR 0062).
//!
//! An import applies a copy of the share file with the unticked lines taken out, through the same
//! code as a whole-file import: [`Keep::All`] takes nothing out.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use achart_draw::theme::{Mode, ThemeFile, Token, Value};
use achart_workspace::share::{
    DefaultsShare, DefaultsVariant, LayoutShare, LayoutWindow, ShareBody, ShareFile, StudyInput,
    StudySetShare,
};

use super::folder::{NamedShare, ReadSetup};

/// One line of an import preview, which the user can untick.
///
/// A plugin's values on one settings layer are one line, so leaving a line out never leaves a
/// layer half-applied.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ImportLine {
    /// One plugin's values on one layer: a preset's values (`variant: None`), or a defaults
    /// file's values for every symbol and timeframe (`variant: None`) or for one variant.
    Settings {
        /// Plugin id.
        plugin: String,
        /// The defaults variant, or `None` for a preset or the defaults for every variant.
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

/// A line that only works with another line of the same file.
///
/// In format 1 only study nodes depend on each other: a node that reads another node's output
/// needs that node. Themes, overlays, presets, defaults and layouts don't refer to each other.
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

/// Every line `file` would show in a preview, whether or not its plugin is installed, in file
/// order.
#[must_use]
pub(super) fn lines_of(file: &ShareFile) -> Vec<ImportLine> {
    match &file.body {
        ShareBody::Theme(theme) | ShareBody::Overlay(theme) => token_lines(theme),
        ShareBody::Preset(preset) => vec![ImportLine::Settings {
            plugin: preset.plugin.clone(),
            variant: None,
        }],
        ShareBody::Defaults(defaults) => defaults_lines(defaults),
        ShareBody::StudySet(set) => set
            .nodes
            .keys()
            .map(|name| ImportLine::StudyNode { name: name.clone() })
            .collect(),
        ShareBody::Layout(layout) => layout_lines(layout),
        ShareBody::Setup(_) => Vec::new(),
    }
}

/// Every [`LineNeed`] in `file`.
#[must_use]
pub(super) fn needs_of(file: &ShareFile) -> Vec<LineNeed> {
    let ShareBody::StudySet(set) = &file.body else {
        return Vec::new();
    };
    let mut needs = Vec::new();
    for (name, node) in &set.nodes {
        for input in node.inputs.values() {
            let need = match input {
                StudyInput::Node { name: upstream, .. } => LineNeed {
                    line: ImportLine::StudyNode { name: name.clone() },
                    needs: ImportLine::StudyNode {
                        name: upstream.clone(),
                    },
                },
                StudyInput::Chart { .. } => continue,
            };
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
/// rather than dropping the dependent line on its own, so it never applies less than the user
/// ticked.
pub(super) fn kept_file(file: &ShareFile, keep: &Keep) -> Result<ShareFile, Box<LineNeed>> {
    if let Some(unmet) = needs_of(file)
        .into_iter()
        .find(|need| keep.keeps(&need.line) && !keep.keeps(&need.needs))
    {
        return Err(Box::new(unmet));
    }
    let mut kept = file.clone();
    match &mut kept.body {
        ShareBody::Theme(theme) | ShareBody::Overlay(theme) => retain_tokens(theme, keep),
        ShareBody::Preset(preset) => {
            let line = ImportLine::Settings {
                plugin: preset.plugin.clone(),
                variant: None,
            };
            if !keep.keeps(&line) {
                preset.values = achart_abi::Settings::new();
            }
        }
        ShareBody::Defaults(defaults) => retain_defaults(defaults, keep),
        ShareBody::StudySet(set) => retain_study_nodes(set, keep),
        ShareBody::Layout(layout) => retain_charts(layout, keep),
        ShareBody::Setup(_) => {}
    }
    Ok(kept)
}

/// Whether keeping lines left `kept` with none of the lines `original` had. Such a file is
/// neither applied nor copied into the user's folders, where an empty copy would replace a file
/// of the same name.
#[must_use]
pub(super) fn emptied(original: &ShareFile, kept: &ShareFile) -> bool {
    !lines_of(original).is_empty() && lines_of(kept).is_empty()
}

/// A copy of `setup` whose files keep only the lines `keep` keeps for them, without the files
/// left with no lines.
///
/// # Errors
///
/// The first unmet [`LineNeed`] in any file.
pub(super) fn kept_setup(setup: &ReadSetup, keep: &SetupKeep) -> Result<ReadSetup, Box<LineNeed>> {
    let one = |named: &NamedShare| -> Result<Option<NamedShare>, Box<LineNeed>> {
        let file = kept_file(&named.file, &keep.for_file(&named.path))?;
        Ok((!emptied(&named.file, &file)).then(|| NamedShare {
            path: named.path.clone(),
            name: named.name.clone(),
            file,
        }))
    };
    let many = |files: &[NamedShare]| -> Result<Vec<NamedShare>, Box<LineNeed>> {
        Ok(files
            .iter()
            .map(one)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect())
    };
    Ok(ReadSetup {
        header: setup.header.clone(),
        theme: setup.theme.as_ref().map(one).transpose()?.flatten(),
        overlays: many(&setup.overlays)?,
        layout: setup.layout.as_ref().map(one).transpose()?.flatten(),
        defaults: setup.defaults.as_ref().map(one).transpose()?.flatten(),
        presets: many(&setup.presets)?,
        study_sets: many(&setup.study_sets)?,
        warnings: setup.warnings.clone(),
    })
}

fn variant_words(variant: &DefaultsVariant) -> String {
    match variant {
        DefaultsVariant::Timeframe(timeframe) => format!("at {timeframe}"),
        DefaultsVariant::Symbol(symbol) => format!("for {symbol}"),
        DefaultsVariant::Both { symbol, timeframe } => format!("for {symbol} at {timeframe}"),
    }
}

/// The token maps of a theme layer with the mode each one sets.
fn token_maps(theme: &ThemeFile) -> [(Option<Mode>, &BTreeMap<Token, Value>); 3] {
    [
        (None, &theme.layer.values),
        (Some(Mode::Light), &theme.layer.light),
        (Some(Mode::Dark), &theme.layer.dark),
    ]
}

fn token_line(mode: Option<Mode>, token: Token) -> ImportLine {
    ImportLine::Token {
        mode,
        token: token.name().into(),
    }
}

fn token_lines(theme: &ThemeFile) -> Vec<ImportLine> {
    token_maps(theme)
        .into_iter()
        .flat_map(|(mode, map)| map.keys().map(move |&token| token_line(mode, token)))
        .collect()
}

fn retain_tokens(theme: &mut ThemeFile, keep: &Keep) {
    let layer = &mut theme.layer;
    for (mode, map) in [
        (None, &mut layer.values),
        (Some(Mode::Light), &mut layer.light),
        (Some(Mode::Dark), &mut layer.dark),
    ] {
        map.retain(|&token, _| keep.keeps(&token_line(mode, token)));
    }
}

fn defaults_lines(defaults: &DefaultsShare) -> Vec<ImportLine> {
    let mut lines = Vec::new();
    for (plugin, entry) in &defaults.plugins {
        if !entry.values.is_empty() {
            lines.push(ImportLine::Settings {
                plugin: plugin.clone(),
                variant: None,
            });
        }
        for variant in entry.variants.keys() {
            lines.push(ImportLine::Settings {
                plugin: plugin.clone(),
                variant: Some(variant.clone()),
            });
        }
    }
    lines
}

fn retain_defaults(defaults: &mut DefaultsShare, keep: &Keep) {
    for (plugin, entry) in &mut defaults.plugins {
        let all = ImportLine::Settings {
            plugin: plugin.clone(),
            variant: None,
        };
        if !keep.keeps(&all) {
            entry.values = achart_abi::Settings::new();
        }
        entry.variants.retain(|variant, _| {
            keep.keeps(&ImportLine::Settings {
                plugin: plugin.clone(),
                variant: Some(variant.clone()),
            })
        });
    }
    defaults
        .plugins
        .retain(|_, entry| !entry.values.is_empty() || !entry.variants.is_empty());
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

/// Keeps the kept charts, and drops a window that had charts and has none left. An empty window
/// in the file stays.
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
/// shares match the order one to one.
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
