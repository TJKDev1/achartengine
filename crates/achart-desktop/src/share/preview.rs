//! Deterministic import preview with ADR 0062 risk marks, migration checks and plugin range
//! validation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use achart_abi::manifest::Permission;
use achart_abi::services::{Version, VersionRange};
use achart_abi::settings_schema::{FieldKind, SettingsSchema};
use achart_abi::tags::LIVE_ORDERS;
use achart_abi::{Setting, Settings};
use achart_core::{ChartId, Graph, NodeId};
use achart_draw::theme::{Mode, ThemeFile};
use achart_host::{Dropped, Grants, LayerValues, Migration, migrate_for};
use achart_workspace::share::{
    DefaultsShare, DefaultsVariant, LayoutShare, PluginNeed, PresetShare, ShareBody, ShareFile,
    ShareKind, StudyInput, StudySetShare, strip_local_settings,
};

use crate::Host;
use crate::host::{LayerTarget, TargetScope, Variant};

use super::folder::{NamedShare, ReadSetup, SetupWarning};
use super::keep::{
    ImportLine, Keep, LineNeed, SetupKeep, kept_file, kept_setup, line_needs_of, lines_of,
};

/// Where a [`ShareFile`] is targeted for preview or import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportTarget {
    /// Copy into user folders only (theme, overlay, preset or defaults), leaving the open
    /// workspace unchanged.
    FolderOnly,
    /// Apply a preset's values onto one settings layer in the open workspace.
    Layer(LayerTarget),
    /// Apply defaults onto the open workspace's defaults layers (`TargetScope::Defaults`).
    WorkspaceDefaults,
    /// Add a study set's nodes onto `chart`, wiring `"chart"` inputs from `source` (or the first
    /// 0-input node owned by `chart` when `source` is `None`).
    Chart {
        /// Target chart that will own the added nodes.
        chart: ChartId,
        /// Optional explicit source node for `"chart"` input wiring.
        source: Option<NodeId>,
    },
    /// Apply a layout share file's windows and charts to the open workspace.
    WorkspaceLayout,
}

/// Targets for previewing or importing a setup folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupImportTarget {
    /// Whether to apply the setup's defaults to the open workspace's defaults layers.
    pub apply_defaults: bool,
    /// Whether to apply the setup's layout to the open workspace.
    pub apply_layout: bool,
    /// Optional target chart and source node for importing the setup's study sets.
    pub study_chart: Option<(ChartId, Option<NodeId>)>,
}

/// Preview of one setting value change.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedChange {
    /// The preview line the change belongs to: its plugin's values on its layer, or the study
    /// node it sets. Stored because the `layer` text doesn't say which defaults variant the
    /// change came from.
    pub line: ImportLine,
    /// Plugin id whose setting changes.
    pub plugin: String,
    /// Human-readable layer description.
    pub layer: String,
    /// Setting field name.
    pub field: String,
    /// Existing value in that layer before import, if known.
    pub previous: Option<Setting>,
    /// Value that will be written.
    pub next: Setting,
}

/// Preview of one node a study set would add.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedNode {
    /// Study-set node identifier.
    pub name: String,
    /// Plugin id that runs the node.
    pub plugin: String,
    /// Optional preset name.
    pub preset: Option<String>,
    /// Migrated, non-local own settings values.
    pub values: Settings,
    /// Input wiring.
    pub inputs: BTreeMap<usize, StudyInput>,
}

impl PlannedNode {
    /// The preview line that adds this node.
    #[must_use]
    pub fn line(&self) -> ImportLine {
        ImportLine::StudyNode {
            name: self.name.clone(),
        }
    }
}

/// Preview of one theme token override.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedToken {
    /// Mode override, or `None` for both modes.
    pub mode: Option<Mode>,
    /// Token name.
    pub token: String,
    /// Value as written.
    pub value: String,
}

impl PlannedToken {
    /// The preview line that sets this token.
    #[must_use]
    pub fn line(&self) -> ImportLine {
        ImportLine::Token {
            mode: self.mode,
            token: self.token.clone(),
        }
    }
}

/// Preview of one chart in a layout share file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedChart {
    /// Window key name.
    pub window: String,
    /// Chart key name.
    pub chart: String,
    /// Symbol name.
    pub symbol: String,
    /// Timeframe string.
    pub timeframe: String,
}

impl PlannedChart {
    /// The preview line that adds this chart.
    #[must_use]
    pub fn line(&self) -> ImportLine {
        ImportLine::LayoutChart {
            window: self.window.clone(),
            chart: self.chart.clone(),
        }
    }
}

/// Plugin requirement problem found during preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginIssue {
    /// Required plugin is not loaded; its values wait until installed.
    Missing {
        /// Plugin id.
        plugin: String,
        /// Required version range if declared in `[needs]`.
        needed: Option<VersionRange>,
    },
    /// Loaded plugin version falls outside the required version range.
    VersionOutOfRange {
        /// Plugin id.
        plugin: String,
        /// Installed plugin version string.
        installed: String,
        /// Required version range.
        needed: VersionRange,
    },
}

/// Schema migration impact reported during preview.
#[derive(Clone, Debug, PartialEq)]
pub enum MigrationNote {
    /// Migrating values from an older settings version dropped or reset fields.
    Dropped {
        /// Plugin id.
        plugin: String,
        /// Target layer label.
        layer: String,
        /// Settings version recorded in the share file.
        from_version: u32,
        /// Installed schema settings version.
        to_version: u32,
        /// Values dropped or reset by migration.
        dropped: Vec<Dropped>,
    },
    /// File was written for a newer settings version than installed; values wait.
    NewerSettings {
        /// Plugin id.
        plugin: String,
        /// Target layer label.
        layer: String,
        /// Settings version recorded in the share file.
        file_version: u32,
        /// Installed schema settings version.
        installed_version: u32,
    },
}

/// Local field found in a share file that will be ignored on import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IgnoredLocal {
    /// Plugin id.
    pub plugin: String,
    /// Layer label.
    pub layer: String,
    /// Local field name.
    pub field: String,
}

/// The three high-risk change marks required by ADR 0062.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RiskMark {
    /// A change affects a node upstream of one or more live brokers' gated `LIVE_ORDERS` inputs.
    UpstreamOfLiveBroker {
        /// Affected node upstream of the live broker(s).
        node: NodeId,
        /// Plugin running that node.
        plugin: String,
        /// Downstream live broker nodes with a gated `LIVE_ORDERS` input.
        brokers: Vec<NodeId>,
    },
    /// A change sets a non-local `str` field of a plugin granted `net` or `user-hosts`.
    NetworkStrField {
        /// Plugin granted `net` or `user-hosts`.
        plugin: String,
        /// Name of the `str` field.
        field: String,
        /// Layer where the field is set.
        layer: String,
    },
    /// A study set adds a node whose plugin holds one or more granted permissions.
    PermissionedStudyNode {
        /// Node name in the study set.
        node: String,
        /// Plugin id.
        plugin: String,
        /// Permissions currently granted to the plugin.
        permissions: Vec<Permission>,
    },
}

/// Complete deterministic preview of importing one [`ShareFile`] before any change is made.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportPreview {
    /// Share file kind.
    pub kind: ShareKind,
    /// Every line the user can untick, in file order. This includes the values of a plugin that
    /// isn't installed, which wait for it (see [`plugin_issues`](Self::plugin_issues)). Pass the
    /// kept lines to [`Host::import_share`] in a [`Keep`](super::Keep).
    pub lines: Vec<ImportLine>,
    /// Lines that need another line. Keeping a line without the line it needs refuses the
    /// import.
    pub line_needs: Vec<LineNeed>,
    /// Setting values that will be set and at which layer.
    pub changes: Vec<PlannedChange>,
    /// Study-set nodes that will be added, in topological order.
    pub added_nodes: Vec<PlannedNode>,
    /// Theme/overlay token overrides.
    pub theme_tokens: Vec<PlannedToken>,
    /// Layout from the file being previewed, or `None` for other file kinds.
    ///
    /// Includes window direction, display order, size shares and chart links even for
    /// [`ImportTarget::FolderOnly`]. Graph import does not apply those fields.
    pub source_layout: Option<LayoutShare>,
    /// Chart rows sorted by window key, then chart key.
    /// For display order see [`Self::source_layout`].
    pub layout_charts: Vec<PlannedChart>,
    /// Missing or out-of-range plugins whose values wait.
    pub plugin_issues: Vec<PluginIssue>,
    /// Migration resets or newer-version waits.
    pub migrations: Vec<MigrationNote>,
    /// Local fields stripped/ignored on import.
    pub ignored_local: Vec<IgnoredLocal>,
    /// Existing graph nodes whose resolved settings change.
    pub affected_nodes: Vec<NodeId>,
    /// The three explicit ADR 0062 high-risk marks.
    pub risks: Vec<RiskMark>,
}

impl ImportPreview {
    fn empty(kind: ShareKind) -> Self {
        Self {
            kind,
            lines: Vec::new(),
            line_needs: Vec::new(),
            changes: Vec::new(),
            added_nodes: Vec::new(),
            theme_tokens: Vec::new(),
            source_layout: None,
            layout_charts: Vec::new(),
            plugin_issues: Vec::new(),
            migrations: Vec::new(),
            ignored_local: Vec::new(),
            affected_nodes: Vec::new(),
            risks: Vec::new(),
        }
    }
}

/// Aggregated preview for importing a whole setup folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetupImportPreview {
    /// Per-file previews in deterministic import order `(relative_path, preview)`.
    pub files: Vec<(String, ImportPreview)>,
    /// Warnings from scanning the setup folder.
    pub warnings: Vec<SetupWarning>,
    /// Combined risk marks across all files in the setup.
    pub risks: Vec<RiskMark>,
    /// Combined plugin issues across all files in the setup.
    pub plugin_issues: Vec<PluginIssue>,
    /// Combined migration notes across all files in the setup.
    pub migrations: Vec<MigrationNote>,
}

/// Prepared values for one plugin/layer after checking needs, migrating and stripping local fields.
pub(super) struct PreparedLayer {
    pub(super) values: Settings,
    pub(super) waiting: bool,
}

/// Manifest-level `[needs]` results from a setup's `about.toml`, propagated into every child file.
pub(super) struct SetupNeeds {
    pub(super) waiting: BTreeSet<String>,
    pub(super) issues: Vec<PluginIssue>,
}

pub(super) fn issue_plugin(issue: &PluginIssue) -> &str {
    match issue {
        PluginIssue::Missing { plugin, .. } | PluginIssue::VersionOutOfRange { plugin, .. } => {
            plugin.as_str()
        }
    }
}

impl Host {
    /// Previews importing `file` at `target` without mutating the graph, running any plugin or
    /// touching disk (ADR 0062).
    #[must_use]
    pub fn preview_share(&self, file: &ShareFile, target: &ImportTarget) -> ImportPreview {
        self.preview_share_with_needs(file, target, None)
    }

    /// Previews the lines selected for [`Self::import_share`] without changing the graph or
    /// touching disk. An empty selection gives a preview with no lines.
    ///
    /// # Errors
    ///
    /// Returns the first unmet [`LineNeed`] if a kept node reads a node left out.
    pub fn preview_kept_share(
        &self,
        file: &ShareFile,
        keep: &Keep,
        target: &ImportTarget,
    ) -> Result<ImportPreview, Box<LineNeed>> {
        Ok(self.preview_share(&kept_file(file, keep)?, target))
    }

    pub(super) fn preview_share_with_needs(
        &self,
        file: &ShareFile,
        target: &ImportTarget,
        extra: Option<&SetupNeeds>,
    ) -> ImportPreview {
        let mut preview = ImportPreview::empty(file.kind());
        preview.lines = lines_of(file);
        preview.line_needs = line_needs_of(file);
        let mut waiting = self.check_plugin_needs(file, &mut preview.plugin_issues);
        if let Some(extra) = extra {
            waiting.extend(extra.waiting.iter().cloned());
            let referenced: BTreeSet<String> = referenced_plugins(&file.body).into_iter().collect();
            for issue in &extra.issues {
                if referenced.contains(issue_plugin(issue))
                    && !preview.plugin_issues.contains(issue)
                {
                    preview.plugin_issues.push(issue.clone());
                }
            }
        }
        let mut builder = PreviewBuilder {
            host: self,
            file,
            waiting,
            preview,
        };
        builder.build(target);
        builder.preview
    }

    /// Evaluates `[needs]` from a setup's `about.toml` so both preview and import apply them to
    /// every child file in the setup.
    pub(super) fn check_setup_needs(&self, setup: &ReadSetup) -> SetupNeeds {
        let mut issues = Vec::new();
        let manifest_needs: BTreeMap<String, Option<&PluginNeed>> = setup
            .header
            .needs
            .iter()
            .map(|(id, need)| (id.clone(), Some(need)))
            .collect();
        let waiting = self.check_needs_map(manifest_needs, &mut issues);
        SetupNeeds { waiting, issues }
    }

    /// Previews the lines selected for [`Self::import_setup`] without changing the graph or
    /// touching disk. Files that lose all their lines are omitted.
    ///
    /// # Errors
    ///
    /// Returns the first unmet [`LineNeed`] in any file.
    pub fn preview_kept_setup(
        &self,
        setup: &ReadSetup,
        keep: &SetupKeep,
        target: &SetupImportTarget,
    ) -> Result<SetupImportPreview, Box<LineNeed>> {
        Ok(self.preview_setup(&kept_setup(setup, keep)?, target))
    }

    /// Previews importing a loaded setup folder without mutating the graph or touching disk.
    #[must_use]
    pub fn preview_setup(
        &self,
        setup: &ReadSetup,
        target: &SetupImportTarget,
    ) -> SetupImportPreview {
        let setup_needs = self.check_setup_needs(setup);
        let mut out = SetupImportPreview {
            warnings: setup.warnings.clone(),
            plugin_issues: setup_needs.issues.clone(),
            ..SetupImportPreview::default()
        };
        if let Some(theme) = &setup.theme {
            self.push_setup_preview(theme, &ImportTarget::FolderOnly, &setup_needs, &mut out);
        }
        for overlay in &setup.overlays {
            self.push_setup_preview(overlay, &ImportTarget::FolderOnly, &setup_needs, &mut out);
        }
        if let Some(layout) = &setup.layout {
            let layout_target = if target.apply_layout {
                ImportTarget::WorkspaceLayout
            } else {
                ImportTarget::FolderOnly
            };
            self.push_setup_preview(layout, &layout_target, &setup_needs, &mut out);
        }
        if let Some(defaults) = &setup.defaults {
            let defaults_target = if target.apply_defaults {
                ImportTarget::WorkspaceDefaults
            } else {
                ImportTarget::FolderOnly
            };
            self.push_setup_preview(defaults, &defaults_target, &setup_needs, &mut out);
        }
        for preset in &setup.presets {
            self.push_setup_preview(preset, &ImportTarget::FolderOnly, &setup_needs, &mut out);
        }
        for study in &setup.study_sets {
            let study_target = match target.study_chart {
                Some((chart, source)) => ImportTarget::Chart { chart, source },
                None => ImportTarget::FolderOnly,
            };
            self.push_setup_preview(study, &study_target, &setup_needs, &mut out);
        }
        out
    }

    fn push_setup_preview(
        &self,
        named: &NamedShare,
        target: &ImportTarget,
        extra: &SetupNeeds,
        out: &mut SetupImportPreview,
    ) {
        let preview = self.preview_share_with_needs(&named.file, target, Some(extra));
        out.risks.extend(preview.risks.iter().cloned());
        for issue in &preview.plugin_issues {
            if !out.plugin_issues.contains(issue) {
                out.plugin_issues.push(issue.clone());
            }
        }
        out.migrations.extend(preview.migrations.iter().cloned());
        out.files.push((named.path.clone(), preview));
    }

    /// Checks every plugin named in `file.header.needs` or referenced by `file.body`, recording
    /// missing or out-of-range plugins and returning the set of plugins whose values must wait.
    pub(super) fn check_plugin_needs(
        &self,
        file: &ShareFile,
        issues: &mut Vec<PluginIssue>,
    ) -> BTreeSet<String> {
        let mut plugins: BTreeMap<String, Option<&PluginNeed>> = file
            .header
            .needs
            .iter()
            .map(|(id, need)| (id.clone(), Some(need)))
            .collect();
        for id in referenced_plugins(&file.body) {
            plugins.entry(id).or_insert(None);
        }
        self.check_needs_map(plugins, issues)
    }

    fn check_needs_map(
        &self,
        plugins: BTreeMap<String, Option<&PluginNeed>>,
        issues: &mut Vec<PluginIssue>,
    ) -> BTreeSet<String> {
        let mut waiting = BTreeSet::new();
        for (plugin, need) in plugins {
            let Some(manifest) = self.manifest(&plugin) else {
                waiting.insert(plugin.clone());
                issues.push(PluginIssue::Missing {
                    plugin,
                    needed: need.map(|n| n.version.clone()),
                });
                continue;
            };
            if let Some(need) = need
                && !version_matches(&manifest.version, &need.version)
            {
                waiting.insert(plugin.clone());
                issues.push(PluginIssue::VersionOutOfRange {
                    plugin,
                    installed: manifest.version.clone(),
                    needed: need.version.clone(),
                });
            }
        }
        waiting
    }

    /// Migrates `values` from `file_version` to the loaded schema's version, strips `local`
    /// fields (including fields renamed into local fields), and appends migration/local notes.
    pub(super) fn prepare_plugin_values(
        &self,
        plugin: &str,
        layer_label: &str,
        file_version: u32,
        values: &Settings,
    ) -> (PreparedLayer, Option<MigrationNote>, Vec<IgnoredLocal>) {
        let Ok(schema) = self.schema_of(plugin) else {
            return (
                PreparedLayer {
                    values: values.clone(),
                    waiting: false,
                },
                None,
                Vec::new(),
            );
        };
        let (migrated, note) = match migrate_for(schema, file_version, values.clone(), Some(plugin))
        {
            Migration::Newer => {
                let note = MigrationNote::NewerSettings {
                    plugin: plugin.into(),
                    layer: layer_label.into(),
                    file_version,
                    installed_version: schema.version,
                };
                return (
                    PreparedLayer {
                        values: Settings::new(),
                        waiting: true,
                    },
                    Some(note),
                    Vec::new(),
                );
            }
            Migration::Current { values, dropped } => {
                let note = (!dropped.is_empty()).then(|| MigrationNote::Dropped {
                    plugin: plugin.into(),
                    layer: layer_label.into(),
                    from_version: file_version,
                    to_version: schema.version,
                    dropped,
                });
                (values, note)
            }
        };
        let (kept, stripped) = strip_local_settings(schema, &migrated);
        let ignored = stripped
            .into_iter()
            .map(|field| IgnoredLocal {
                plugin: plugin.into(),
                layer: layer_label.into(),
                field,
            })
            .collect();
        (
            PreparedLayer {
                values: kept,
                waiting: false,
            },
            note,
            ignored,
        )
    }

    fn existing_layer_settings(&self, target: &LayerTarget) -> Option<Settings> {
        match self.settings_layer(target).ok().flatten()? {
            LayerValues::Applied(values) => Some(values),
            LayerValues::Newer(_) | LayerValues::Unreadable => None,
        }
    }
}

/// Computes every node in `graph` upstream of a live broker's gated `LIVE_ORDERS` input port,
/// mapping each upstream [`NodeId`] to the sorted live broker [`NodeId`]s it can reach (ADR 0031,
/// ADR 0062).
#[must_use]
pub fn upstream_of_live_brokers(graph: &Graph) -> BTreeMap<NodeId, Vec<NodeId>> {
    let mut upstream: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
    for (broker, _) in graph.descriptions() {
        let Some(inputs) = graph.inputs(broker) else {
            continue;
        };
        let gated_ports: Vec<usize> = inputs
            .iter()
            .enumerate()
            .filter_map(|(port, schema)| {
                schema
                    .tags
                    .iter()
                    .any(|tag| tag == LIVE_ORDERS)
                    .then_some(port)
            })
            .collect();
        if gated_ports.is_empty() {
            continue;
        }
        trace_upstream_to_broker(graph, broker, &gated_ports, &mut upstream);
    }
    upstream
        .into_iter()
        .map(|(node, brokers)| (node, brokers.into_iter().collect()))
        .collect()
}

/// The preview line, plugin and layer label one batch of setting changes belongs to, passed as
/// one argument to keep `record_changes` within clippy's argument limit.
struct ChangeBatch<'a> {
    line: ImportLine,
    plugin: &'a str,
    layer: &'a str,
}

/// Accumulates preview details for one [`ShareFile`] against a [`Host`].
struct PreviewBuilder<'a> {
    host: &'a Host,
    file: &'a ShareFile,
    waiting: BTreeSet<String>,
    preview: ImportPreview,
}

impl PreviewBuilder<'_> {
    fn build(&mut self, target: &ImportTarget) {
        match &self.file.body {
            ShareBody::Theme(theme) | ShareBody::Overlay(theme) => {
                preview_theme(theme, &mut self.preview.theme_tokens);
            }
            ShareBody::Preset(preset) => self.preview_preset(preset, target),
            ShareBody::Defaults(defaults) => self.preview_defaults(defaults, target),
            ShareBody::StudySet(set) => self.preview_study_set(set, target),
            ShareBody::Layout(layout) => preview_layout(layout, &mut self.preview),
            ShareBody::Setup(_) => {}
        }
    }

    fn prepare(&mut self, plugin: &str, label: &str, values: &Settings) -> PreparedLayer {
        let version = file_settings_version(self.file, plugin);
        let (prepared, note, ignored) = self
            .host
            .prepare_plugin_values(plugin, label, version, values);
        if let Some(note) = note {
            self.preview.migrations.push(note);
        }
        self.preview.ignored_local.extend(ignored);
        prepared
    }

    fn preview_preset(&mut self, preset: &PresetShare, target: &ImportTarget) {
        if self.waiting.contains(&preset.plugin) {
            return;
        }
        let layer_target = match target {
            ImportTarget::Layer(layer) if layer.plugin == preset.plugin => Some(layer.clone()),
            ImportTarget::FolderOnly
            | ImportTarget::Layer(_)
            | ImportTarget::WorkspaceDefaults
            | ImportTarget::Chart { .. }
            | ImportTarget::WorkspaceLayout => None,
        };
        let label = layer_target.as_ref().map_or_else(
            || format!("preset for `{}`", preset.plugin),
            ToString::to_string,
        );
        let prepared = self.prepare(&preset.plugin, &label, &preset.values);
        if prepared.values.is_empty() {
            return;
        }
        let prev = layer_target
            .as_ref()
            .and_then(|t| self.host.existing_layer_settings(t));
        let source = ChangeBatch {
            line: ImportLine::Settings {
                plugin: preset.plugin.clone(),
                variant: None,
            },
            plugin: &preset.plugin,
            layer: &label,
        };
        self.record_changes(&source, prev.as_ref(), &prepared.values);
        if let Some(layer_target) = layer_target
            && self.host.schema_of(&preset.plugin).is_ok()
        {
            self.mark_affected_and_broker_risks(&[(layer_target, prepared.values)]);
        }
    }

    fn preview_defaults(&mut self, defaults: &DefaultsShare, target: &ImportTarget) {
        let mut batch = Vec::new();
        for (plugin, entry) in &defaults.plugins {
            if self.waiting.contains(plugin) {
                continue;
            }
            if !entry.values.is_empty() {
                self.collect_default_layer(plugin, None, &entry.values, &mut batch);
            }
            for (variant, values) in &entry.variants {
                self.collect_default_layer(plugin, Some(variant), values, &mut batch);
            }
        }
        if matches!(target, ImportTarget::WorkspaceDefaults) && !batch.is_empty() {
            self.mark_affected_and_broker_risks(&batch);
        }
    }

    fn collect_default_layer(
        &mut self,
        plugin: &str,
        variant: Option<&DefaultsVariant>,
        raw_values: &Settings,
        batch: &mut Vec<(LayerTarget, Settings)>,
    ) {
        let layer = LayerTarget {
            plugin: plugin.into(),
            scope: TargetScope::Defaults,
            variant: variant.map_or(Variant::All, to_host_variant),
        };
        let label = layer.to_string();
        let prepared = self.prepare(&layer.plugin, &label, raw_values);
        if prepared.values.is_empty() {
            return;
        }
        let prev = self.host.existing_layer_settings(&layer);
        let source = ChangeBatch {
            line: ImportLine::Settings {
                plugin: plugin.into(),
                variant: variant.cloned(),
            },
            plugin,
            layer: &label,
        };
        self.record_changes(&source, prev.as_ref(), &prepared.values);
        if self.host.schema_of(&layer.plugin).is_ok() {
            batch.push((layer, prepared.values));
        }
    }

    fn preview_study_set(&mut self, set: &StudySetShare, target: &ImportTarget) {
        if !matches!(target, ImportTarget::Chart { .. }) {
            return;
        }
        let Ok(order) = set.topological_order() else {
            return;
        };
        let mut skipped = BTreeSet::new();
        for name in order {
            let Some(node) = set.nodes.get(name) else {
                continue;
            };
            let upstream_skipped = node.inputs.values().any(|input| match input {
                StudyInput::Node { name: target, .. } => skipped.contains(target.as_str()),
                StudyInput::Chart { .. } => false,
            });
            if self.waiting.contains(&node.plugin) || upstream_skipped {
                skipped.insert(name.to_owned());
                continue;
            }
            let label = format!("study node `{name}`");
            let prepared = self.prepare(&node.plugin, &label, &node.values);
            if prepared.waiting {
                skipped.insert(name.to_owned());
                continue;
            }
            let source = ChangeBatch {
                line: ImportLine::StudyNode { name: name.into() },
                plugin: &node.plugin,
                layer: &label,
            };
            self.record_changes(&source, None, &prepared.values);
            if let Some(grants) = self.host.grants(&node.plugin)
                && !grants.permissions().is_empty()
            {
                self.preview.risks.push(RiskMark::PermissionedStudyNode {
                    node: name.into(),
                    plugin: node.plugin.clone(),
                    permissions: grants.permissions().to_vec(),
                });
            }
            self.preview.added_nodes.push(PlannedNode {
                name: name.into(),
                plugin: node.plugin.clone(),
                preset: node.preset.clone(),
                values: prepared.values,
                inputs: node.inputs.clone(),
            });
        }
    }

    fn record_changes(
        &mut self,
        source: &ChangeBatch<'_>,
        previous: Option<&Settings>,
        values: &Settings,
    ) {
        let ChangeBatch {
            ref line,
            plugin,
            layer,
        } = *source;
        let schema = self.host.schema_of(plugin).ok();
        let net_granted = self
            .host
            .grants(plugin)
            .is_some_and(|grants| has_network_grant(&grants));
        for (field, value) in values.iter() {
            self.preview.changes.push(PlannedChange {
                line: line.clone(),
                plugin: plugin.into(),
                layer: layer.into(),
                field: field.into(),
                previous: previous.and_then(|s| s.get(field).cloned()),
                next: value.clone(),
            });
            if net_granted && is_str_field(schema, field, value) {
                self.preview.risks.push(RiskMark::NetworkStrField {
                    plugin: plugin.into(),
                    field: field.into(),
                    layer: layer.into(),
                });
            }
        }
    }

    fn mark_affected_and_broker_risks(&mut self, batch: &[(LayerTarget, Settings)]) {
        let affected = self.host.preview_layer_batch(batch);
        let upstream = upstream_of_live_brokers(self.host.graph());
        for &node in &affected {
            if let Some(brokers) = upstream.get(&node) {
                let plugin = self
                    .host
                    .graph()
                    .description(node)
                    .map(|desc| desc.kind.clone())
                    .unwrap_or_default();
                self.preview.risks.push(RiskMark::UpstreamOfLiveBroker {
                    node,
                    plugin,
                    brokers: brokers.clone(),
                });
            }
        }
        self.preview.affected_nodes = affected;
    }
}

fn trace_upstream_to_broker(
    graph: &Graph,
    broker: NodeId,
    gated_ports: &[usize],
    upstream: &mut BTreeMap<NodeId, BTreeSet<NodeId>>,
) {
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    for conn in graph.connections(broker) {
        if conn.to.node == broker
            && gated_ports.contains(&conn.to.port)
            && visited.insert(conn.from.node)
        {
            queue.push_back(conn.from.node);
        }
    }
    while let Some(cur) = queue.pop_front() {
        upstream.entry(cur).or_default().insert(broker);
        for conn in graph.connections(cur) {
            if conn.to.node != cur {
                continue;
            }
            if visited.insert(conn.from.node) {
                queue.push_back(conn.from.node);
            }
        }
    }
}

pub(super) fn file_settings_version(file: &ShareFile, plugin: &str) -> u32 {
    file.header
        .needs
        .get(plugin)
        .map_or(1, |need| need.settings.max(1))
}

pub(super) fn to_host_variant(variant: &DefaultsVariant) -> Variant {
    match variant {
        DefaultsVariant::Timeframe(tf) => Variant::Timeframe(tf.clone()),
        DefaultsVariant::Symbol(sym) => Variant::Symbol(sym.clone()),
        DefaultsVariant::Both { symbol, timeframe } => Variant::Both {
            symbol: symbol.clone(),
            timeframe: timeframe.clone(),
        },
    }
}

fn preview_theme(theme: &ThemeFile, out: &mut Vec<PlannedToken>) {
    for (mode, name, value) in super::keep::theme_values(theme) {
        out.push(PlannedToken {
            mode,
            token: name.into(),
            value: value.to_string(),
        });
    }
}

fn preview_layout(layout: &LayoutShare, preview: &mut ImportPreview) {
    preview.source_layout = Some(layout.clone());
    for (window_name, window) in &layout.windows {
        for (chart_name, chart) in &window.charts {
            preview.layout_charts.push(PlannedChart {
                window: window_name.clone(),
                chart: chart_name.clone(),
                symbol: chart.symbol.clone(),
                timeframe: chart.timeframe.clone(),
            });
        }
    }
}

fn referenced_plugins(body: &ShareBody) -> Vec<String> {
    match body {
        ShareBody::Preset(preset) => vec![preset.plugin.clone()],
        ShareBody::Defaults(defaults) => defaults.plugins.keys().cloned().collect(),
        ShareBody::StudySet(set) => set.nodes.values().map(|node| node.plugin.clone()).collect(),
        ShareBody::Theme(_)
        | ShareBody::Overlay(_)
        | ShareBody::Layout(_)
        | ShareBody::Setup(_) => Vec::new(),
    }
}

pub(super) fn version_matches(installed: &str, range: &VersionRange) -> bool {
    match Version::parse(installed) {
        Some(version) => range.contains(version),
        None => *range == VersionRange::any(),
    }
}

fn has_network_grant(grants: &Grants) -> bool {
    grants
        .permissions()
        .iter()
        .any(|permission| match permission {
            Permission::Net(hosts) => !hosts.is_empty(),
            Permission::UserHosts => true,
            Permission::Storage
            | Permission::Secrets(_)
            | Permission::Orders(_)
            | Permission::ReadGraph
            | Permission::Notify
            | Permission::Clipboard
            | Permission::FilesPick
            | Permission::Bus { .. } => false,
        })
}

fn is_str_field(schema: Option<&SettingsSchema>, field_name: &str, value: &Setting) -> bool {
    let Some(schema) = schema else {
        return matches!(value, Setting::Str(_));
    };
    let Some(field) = schema.field(field_name) else {
        return false;
    };
    match field.kind {
        FieldKind::Text { .. }
        | FieldKind::Choice { .. }
        | FieldKind::Colour { .. }
        | FieldKind::LineStyle { .. }
        | FieldKind::Column { .. } => true,
        FieldKind::Int { .. } | FieldKind::F64 { .. } | FieldKind::Bool { .. } => false,
    }
}
