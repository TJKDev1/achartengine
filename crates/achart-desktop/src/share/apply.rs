//! Atomic import execution in one labeled undo group plus safe user-folder copying (ADR 0062).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use achart_abi::Settings;
use achart_core::{
    AbandonError, ChartError, ChartId, ChartState, ConnectError, NodeId, Owner, WindowId,
};
use achart_workspace::share::{
    DefaultsShare, LayoutShare, PresetShare, ShareBody, ShareFile, ShareKind, StudyInput,
    StudySetShare,
};

use crate::host::{LayerTarget, StackError, TargetScope, Variant};
use crate::{DesktopError, Host};

use super::folder::{NamedShare, ReadSetup, ShareFileError, UserShareFolders};
use super::keep::{Keep, LineNeed, SetupKeep, emptied, kept_file, kept_setup};
use super::preview::{
    ImportPreview, ImportTarget, PluginIssue, SetupImportTarget, SetupNeeds, file_settings_version,
    issue_plugin, to_host_variant,
};

/// Result of importing one [`ShareFile`].
#[derive(Clone, Debug, PartialEq)]
pub struct ImportOutcome {
    /// Destination path if the share file was copied into [`UserShareFolders`].
    pub copied_to: Option<PathBuf>,
    /// Existing nodes replaced because layer values changed their resolved settings.
    pub replaced_nodes: Vec<NodeId>,
    /// Study-set nodes added, mapped from study-set name to graph [`NodeId`].
    pub added_nodes: BTreeMap<String, NodeId>,
    /// Study-set node names skipped because their plugin (or an upstream dependency) waited.
    pub skipped_nodes: Vec<String>,
    /// Charts created by a layout import, mapped from `(window_name, chart_name)` to [`ChartId`].
    pub added_charts: BTreeMap<(String, String), ChartId>,
    /// Plugins missing or out of range whose values waited instead of failing the import.
    pub waiting_plugins: Vec<PluginIssue>,
    /// Preview summary computed for the import.
    pub preview: ImportPreview,
}

/// Result of importing a whole setup folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SetupImportOutcome {
    /// Paths of theme, overlay, defaults and preset files copied into user folders.
    pub copied_files: Vec<PathBuf>,
    /// Per-file outcomes for workspace edits applied inside the single undo group.
    pub files: Vec<(String, ImportOutcome)>,
}

/// Why importing a share file or setup failed. On workspace error, the undo group is abandoned so
/// no partial edit remains.
#[derive(Debug)]
pub enum ShareImportError {
    /// Target kind does not match the share file's kind.
    TargetMismatch {
        /// Share file kind.
        kind: ShareKind,
        /// Expected target description.
        expected: &'static str,
    },
    /// Preset target layer belongs to a different plugin than the preset.
    WrongPlugin {
        /// Preset's plugin id.
        preset: String,
        /// Target layer's plugin id.
        target: String,
    },
    /// Copying the share file into user folders failed.
    Copy(ShareFileError),
    /// Settings stack or layer edit failed.
    Stack(StackError),
    /// Adding a study-set node failed.
    AddNode {
        /// Study-set node name.
        node: String,
        /// Underlying host error.
        error: Box<DesktopError>,
    },
    /// Wiring a study-set node input failed.
    Connect {
        /// Study-set node name.
        node: String,
        /// Input port index.
        port: usize,
        /// Graph connection error.
        error: ConnectError,
    },
    /// Target chart does not exist in the graph.
    NoSuchChart(ChartId),
    /// Study-set node requested `"chart"` input wiring, but the chart has no source node.
    NoChartSource(ChartId),
    /// Graph refused a layout chart or window edit.
    Chart(ChartError),
    /// The kept lines include a line without the line it needs.
    NeedsLine(Box<LineNeed>),
    /// A workspace edit failed partway and rolling back the undo group also failed.
    NotTakenBack {
        /// The edit failure that triggered rollback.
        edit: Box<Self>,
        /// Why abandoning the group failed.
        undo: Box<AbandonError>,
    },
}

impl fmt::Display for ShareImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetMismatch { kind, expected } => {
                write!(
                    f,
                    "can't import `{kind}` with that target; expected {expected}"
                )
            }
            Self::WrongPlugin { preset, target } => {
                write!(f, "preset is for `{preset}`, not `{target}`")
            }
            Self::Copy(error) => write!(f, "{error}"),
            Self::Stack(error) => write!(f, "{error}"),
            Self::AddNode { node, error } => {
                write!(f, "couldn't add study node `{node}`: {error}")
            }
            Self::Connect { node, port, error } => {
                write!(f, "couldn't wire study node `{node}` input {port}: {error}")
            }
            Self::NoSuchChart(chart) => write!(f, "the graph has no {chart}"),
            Self::NoChartSource(chart) => {
                write!(f, "{chart} has no source node to wire `chart` inputs from")
            }
            Self::Chart(error) => write!(f, "{error}"),
            Self::NeedsLine(need) => {
                let LineNeed { line, needs } = need.as_ref();
                write!(f, "can't import {line} without {needs}, which was left out")
            }
            Self::NotTakenBack { edit, undo } => {
                write!(f, "{edit}, and rolling back the group failed: {undo}")
            }
        }
    }
}

impl std::error::Error for ShareImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Copy(error) => Some(error),
            Self::Stack(error) => Some(error),
            Self::AddNode { error, .. } => Some(error),
            Self::Connect { error, .. } => Some(error),
            Self::Chart(error) => Some(error),
            Self::NotTakenBack { edit, .. } => Some(edit),
            Self::TargetMismatch { .. }
            | Self::WrongPlugin { .. }
            | Self::NoSuchChart(_)
            | Self::NoChartSource(_)
            | Self::NeedsLine(_) => None,
        }
    }
}

impl Host {
    /// Imports the lines of `file` named `name` that `keep` keeps at `target`, validating target
    /// and copy destination up front, applying all workspace edits atomically inside one labeled
    /// undo group (ADR 0062), and copying the kept lines into `folders` once workspace edits
    /// succeed. [`Keep::All`] imports the whole file.
    ///
    /// When `keep` leaves out every line the file has, nothing is applied or copied and no undo
    /// group is recorded.
    ///
    /// Note: [`achart_workspace::share::StudyNode::preset`] (pending #330) and
    /// [`achart_workspace::share::LayoutWindow`]'s `direction`/`order`/`shares` and
    /// [`achart_workspace::share::LayoutChart::link`] (pending #299) are preserved in the share
    /// format and preview, and are not yet applied to the graph.
    ///
    /// # Errors
    ///
    /// A [`ShareImportError`] if target or destination validation fails, `keep` keeps a line
    /// without the line it needs ([`ShareImportError::NeedsLine`], before any change), copying
    /// fails, or a workspace edit fails (in which case the undo group is abandoned so the graph
    /// stays unchanged and no destination file is written on graph failure).
    #[expect(
        clippy::too_many_arguments,
        reason = "the file, its name, the kept lines, the target and the copy folders are \
                  independent inputs; a struct holding them would exist only for this call"
    )]
    pub fn import_share(
        &mut self,
        name: &str,
        file: &ShareFile,
        keep: &Keep,
        target: &ImportTarget,
        folders: Option<&UserShareFolders>,
    ) -> Result<ImportOutcome, ShareImportError> {
        validate_target(file, target)?;
        validate_copy_destination(name, file, folders)?;
        let kept = kept_file(file, keep).map_err(ShareImportError::NeedsLine)?;
        let label = import_label(name, file);
        let opts = if emptied(file, &kept) {
            ApplyOptions {
                copy: None,
                group_label: None,
                extra_needs: None,
            }
        } else {
            ApplyOptions {
                copy: Some((name, folders)),
                group_label: Some(&label),
                extra_needs: None,
            }
        };
        self.apply_share(&kept, target, opts)
    }

    /// Imports the lines of a loaded setup folder that `keep` keeps, validating all copy
    /// destinations up front, applying all requested workspace edits inside one labeled undo
    /// group, and copying its theme, overlays, defaults and presets into `folders` once workspace
    /// edits succeed. [`SetupKeep::All`] imports the whole setup; a file left with none of its
    /// lines is neither applied nor copied.
    ///
    /// Note: [`achart_workspace::share::StudyNode::preset`] (pending #330) and
    /// [`achart_workspace::share::LayoutWindow`]'s `direction`/`order`/`shares` and
    /// [`achart_workspace::share::LayoutChart::link`] (pending #299) are preserved in the share
    /// format and preview, and are not yet applied to the graph.
    ///
    /// # Errors
    ///
    /// A [`ShareImportError`] if `keep` keeps a line without the line it needs, or destination
    /// validation, any workspace edit, or any copy fails. On failure during workspace edits or
    /// copying, every graph edit made so far in the setup is rolled back atomically.
    #[expect(
        clippy::too_many_arguments,
        reason = "the setup, its name, the kept lines, the target and the copy folders are \
                  independent inputs; a struct holding them would exist only for this call"
    )]
    pub fn import_setup(
        &mut self,
        name: &str,
        setup: &ReadSetup,
        keep: &SetupKeep,
        target: &SetupImportTarget,
        folders: Option<&UserShareFolders>,
    ) -> Result<SetupImportOutcome, ShareImportError> {
        let setup = &kept_setup(setup, keep).map_err(ShareImportError::NeedsLine)?;
        validate_setup_destinations(setup, folders)?;
        let setup_needs = self.check_setup_needs(setup);
        let mut outcome = SetupImportOutcome::default();
        let display = setup.header.about.name.as_deref().unwrap_or(name);
        let label = format!("Import setup \"{display}\"");
        self.in_labeled_group(&label, |host| {
            apply_setup_parts(host, setup, target, &setup_needs, &mut outcome.files)?;
            copy_setup_files(host, setup, folders, &mut outcome.copied_files)?;
            Ok(())
        })?;
        Ok(outcome)
    }

    fn apply_share(
        &mut self,
        file: &ShareFile,
        target: &ImportTarget,
        opts: ApplyOptions<'_>,
    ) -> Result<ImportOutcome, ShareImportError> {
        validate_target(file, target)?;
        let preview = self.preview_share_with_needs(file, target, opts.extra_needs);
        let waiting: BTreeSet<String> = preview
            .plugin_issues
            .iter()
            .map(|issue| issue_plugin(issue).to_owned())
            .collect();
        let mut outcome = ImportOutcome {
            copied_to: None,
            replaced_nodes: Vec::new(),
            added_nodes: BTreeMap::new(),
            skipped_nodes: Vec::new(),
            added_charts: BTreeMap::new(),
            waiting_plugins: preview.plugin_issues.clone(),
            preview,
        };
        if matches!(target, ImportTarget::FolderOnly) {
            if let Some((name, folders)) = opts.copy {
                outcome.copied_to = copy_if_requested(self, name, file, folders)?;
            }
            return Ok(outcome);
        }
        let mut run = |host: &mut Self| {
            let mut ctx = ApplyContext {
                host,
                file,
                waiting: &waiting,
                outcome: &mut outcome,
            };
            ctx.apply(target)?;
            if let Some((name, folders)) = opts.copy {
                outcome.copied_to = copy_if_requested(host, name, file, folders)?;
            }
            Ok(())
        };
        match opts.group_label {
            Some(label) => self.in_labeled_group(label, run)?,
            None => run(self)?,
        }
        Ok(outcome)
    }

    fn in_labeled_group(
        &mut self,
        label: &str,
        edits: impl FnOnce(&mut Self) -> Result<(), ShareImportError>,
    ) -> Result<(), ShareImportError> {
        self.graph_mut().begin_group_with_label(label);
        match edits(self) {
            Ok(()) => {
                self.graph_mut().end_group();
                Ok(())
            }
            Err(edit) => match self.with_factory(|graph, factory| graph.abandon_group(factory)) {
                Ok(_walked) => Err(edit),
                Err(undo) => Err(ShareImportError::NotTakenBack {
                    edit: Box::new(edit),
                    undo: Box::new(undo),
                }),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct ApplyOptions<'a> {
    copy: Option<(&'a str, Option<&'a UserShareFolders>)>,
    group_label: Option<&'a str>,
    extra_needs: Option<&'a SetupNeeds>,
}

fn apply_setup_parts(
    host: &mut Host,
    setup: &ReadSetup,
    target: &SetupImportTarget,
    extra: &SetupNeeds,
    files: &mut Vec<(String, ImportOutcome)>,
) -> Result<(), ShareImportError> {
    let part_opts = || ApplyOptions {
        copy: None,
        group_label: None,
        extra_needs: Some(extra),
    };
    if target.apply_layout
        && let Some(layout) = &setup.layout
    {
        let res = host.apply_share(&layout.file, &ImportTarget::WorkspaceLayout, part_opts())?;
        files.push((layout.path.clone(), res));
    }
    if target.apply_defaults
        && let Some(defaults) = &setup.defaults
    {
        let res = host.apply_share(
            &defaults.file,
            &ImportTarget::WorkspaceDefaults,
            part_opts(),
        )?;
        files.push((defaults.path.clone(), res));
    }
    if let Some((chart, source)) = target.study_chart {
        for study in &setup.study_sets {
            let study_target = ImportTarget::Chart { chart, source };
            let res = host.apply_share(&study.file, &study_target, part_opts())?;
            files.push((study.path.clone(), res));
        }
    }
    Ok(())
}

/// Workspace apply state for one [`ShareFile`] inside an open undo group.
struct ApplyContext<'a> {
    host: &'a mut Host,
    file: &'a ShareFile,
    waiting: &'a BTreeSet<String>,
    outcome: &'a mut ImportOutcome,
}

impl ApplyContext<'_> {
    fn apply(&mut self, target: &ImportTarget) -> Result<(), ShareImportError> {
        match (&self.file.body, target) {
            (ShareBody::Preset(preset), ImportTarget::Layer(layer)) => {
                self.apply_preset_layer(preset, layer)
            }
            (ShareBody::Defaults(defaults), ImportTarget::WorkspaceDefaults) => {
                self.apply_defaults_layers(defaults)
            }
            (ShareBody::StudySet(set), ImportTarget::Chart { chart, source }) => {
                self.apply_study_set(set, *chart, *source)
            }
            (ShareBody::Layout(layout), ImportTarget::WorkspaceLayout) => self.apply_layout(layout),
            (
                ShareBody::Theme(_) | ShareBody::Overlay(_) | ShareBody::Setup(_),
                ImportTarget::FolderOnly
                | ImportTarget::Layer(_)
                | ImportTarget::WorkspaceDefaults
                | ImportTarget::Chart { .. }
                | ImportTarget::WorkspaceLayout,
            )
            | (
                ShareBody::Preset(_)
                | ShareBody::Defaults(_)
                | ShareBody::StudySet(_)
                | ShareBody::Layout(_),
                ImportTarget::FolderOnly
                | ImportTarget::Layer(_)
                | ImportTarget::WorkspaceDefaults
                | ImportTarget::Chart { .. }
                | ImportTarget::WorkspaceLayout,
            ) => Ok(()),
        }
    }

    fn apply_preset_layer(
        &mut self,
        preset: &PresetShare,
        layer: &LayerTarget,
    ) -> Result<(), ShareImportError> {
        if self.waiting.contains(&preset.plugin) {
            return Ok(());
        }
        let version = file_settings_version(self.file, &preset.plugin);
        let (prepared, _, _) = self.host.prepare_plugin_values(
            &preset.plugin,
            &layer.to_string(),
            version,
            &preset.values,
        );
        if prepared.values.is_empty() {
            return Ok(());
        }
        let replaced = self
            .host
            .apply_layer_batch(&[(layer.clone(), prepared.values)])
            .map_err(ShareImportError::Stack)?;
        self.outcome.replaced_nodes.extend(replaced);
        Ok(())
    }

    fn apply_defaults_layers(&mut self, defaults: &DefaultsShare) -> Result<(), ShareImportError> {
        let mut batch = Vec::new();
        for (plugin, entry) in &defaults.plugins {
            if self.waiting.contains(plugin) || self.host.schema_of(plugin).is_err() {
                continue;
            }
            if let Some(edit) = self.prepare_default_edit(plugin, Variant::All, &entry.values) {
                batch.push(edit);
            }
            for (variant, values) in &entry.variants {
                if let Some(edit) =
                    self.prepare_default_edit(plugin, to_host_variant(variant), values)
                {
                    batch.push(edit);
                }
            }
        }
        if !batch.is_empty() {
            let replaced = self
                .host
                .apply_layer_batch(&batch)
                .map_err(ShareImportError::Stack)?;
            self.outcome.replaced_nodes.extend(replaced);
        }
        Ok(())
    }

    fn prepare_default_edit(
        &self,
        plugin: &str,
        variant: Variant,
        values: &Settings,
    ) -> Option<(LayerTarget, Settings)> {
        if values.is_empty() {
            return None;
        }
        let target = LayerTarget {
            plugin: plugin.into(),
            scope: TargetScope::Defaults,
            variant,
        };
        let version = file_settings_version(self.file, plugin);
        let (prepared, _, _) =
            self.host
                .prepare_plugin_values(plugin, &target.to_string(), version, values);
        (!prepared.values.is_empty()).then_some((target, prepared.values))
    }

    fn apply_study_set(
        &mut self,
        set: &StudySetShare,
        chart: ChartId,
        explicit_source: Option<NodeId>,
    ) -> Result<(), ShareImportError> {
        if self.host.graph().chart(chart).is_none() {
            return Err(ShareImportError::NoSuchChart(chart));
        }
        let chart_source = explicit_source.or_else(|| super::chart_source_node(self.host, chart));
        let order = set
            .topological_order()
            .map_err(|err| ShareImportError::Copy(ShareFileError::Parse(err)))?;
        let mut skipped = BTreeSet::new();
        let mut created: BTreeMap<String, NodeId> = BTreeMap::new();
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
                self.outcome.skipped_nodes.push(name.to_owned());
                continue;
            }
            let version = file_settings_version(self.file, &node.plugin);
            let (prepared, _, _) =
                self.host
                    .prepare_plugin_values(&node.plugin, name, version, &node.values);
            if prepared.waiting {
                skipped.insert(name.to_owned());
                self.outcome.skipped_nodes.push(name.to_owned());
                continue;
            }
            let node_id = self.add_study_node(name, &node.plugin, chart, &prepared.values)?;
            let wiring = StudyWiring {
                chart,
                chart_source,
                created: &created,
            };
            wire_study_node(self.host, name, node_id, &node.inputs, &wiring)?;
            created.insert(name.to_owned(), node_id);
        }
        self.outcome.added_nodes = created;
        Ok(())
    }

    fn add_study_node(
        &mut self,
        name: &str,
        plugin: &str,
        chart: ChartId,
        values: &Settings,
    ) -> Result<NodeId, ShareImportError> {
        let owner = Owner::Chart(chart);
        let (description, own_bytes) = self
            .host
            .prepare_owned_node(plugin, owner, values)
            .map_err(ShareImportError::Stack)?;
        self.host
            .add_owned_with_layer(description, owner, own_bytes)
            .map_err(|error| ShareImportError::AddNode {
                node: name.into(),
                error: Box::new(error),
            })
    }

    fn apply_layout(&mut self, layout: &LayoutShare) -> Result<(), ShareImportError> {
        let mut next_window = match self.host.graph().windows().map(|id| id.0).max() {
            None => 1,
            Some(max) => max
                .checked_add(1)
                .ok_or(ShareImportError::Chart(ChartError::IdsExhausted))?,
        };
        for (window_name, window) in &layout.windows {
            let win_id = WindowId(next_window);
            if !self.host.graph_mut().add_window(win_id) {
                return Err(ShareImportError::Chart(ChartError::IdsExhausted));
            }
            next_window = next_window
                .checked_add(1)
                .ok_or(ShareImportError::Chart(ChartError::IdsExhausted))?;
            for (chart_name, chart) in &window.charts {
                let state = ChartState {
                    symbol: chart.symbol.clone(),
                    timeframe: chart.timeframe.clone(),
                    window: win_id,
                };
                let chart_id = self
                    .host
                    .graph_mut()
                    .add_chart(state)
                    .map_err(ShareImportError::Chart)?;
                self.outcome
                    .added_charts
                    .insert((window_name.clone(), chart_name.clone()), chart_id);
            }
        }
        Ok(())
    }
}

struct StudyWiring<'a> {
    chart: ChartId,
    chart_source: Option<NodeId>,
    created: &'a BTreeMap<String, NodeId>,
}

fn wire_study_node(
    host: &mut Host,
    name: &str,
    node_id: NodeId,
    inputs: &BTreeMap<usize, StudyInput>,
    wiring: &StudyWiring<'_>,
) -> Result<(), ShareImportError> {
    for (&port, input) in inputs {
        let from = match input {
            StudyInput::Chart { port: out_port } => {
                let source = wiring
                    .chart_source
                    .ok_or(ShareImportError::NoChartSource(wiring.chart))?;
                source.output(*out_port)
            }
            StudyInput::Node {
                name: target,
                port: out_port,
            } => {
                let Some(&upstream_id) = wiring.created.get(target) else {
                    continue;
                };
                upstream_id.output(*out_port)
            }
        };
        host.graph_mut()
            .connect(from, node_id.input(port))
            .map_err(|error| ShareImportError::Connect {
                node: name.into(),
                port,
                error,
            })?;
    }
    Ok(())
}

fn validate_target(file: &ShareFile, target: &ImportTarget) -> Result<(), ShareImportError> {
    let mismatch = |expected| {
        Err(ShareImportError::TargetMismatch {
            kind: file.kind(),
            expected,
        })
    };
    match &file.body {
        ShareBody::Theme(_) | ShareBody::Overlay(_) => match target {
            ImportTarget::FolderOnly => Ok(()),
            ImportTarget::Layer(_)
            | ImportTarget::WorkspaceDefaults
            | ImportTarget::Chart { .. }
            | ImportTarget::WorkspaceLayout => mismatch("ImportTarget::FolderOnly"),
        },
        ShareBody::Preset(preset) => match target {
            ImportTarget::FolderOnly => Ok(()),
            ImportTarget::Layer(layer) if layer.plugin == preset.plugin => Ok(()),
            ImportTarget::Layer(layer) => Err(ShareImportError::WrongPlugin {
                preset: preset.plugin.clone(),
                target: layer.plugin.clone(),
            }),
            ImportTarget::WorkspaceDefaults
            | ImportTarget::Chart { .. }
            | ImportTarget::WorkspaceLayout => {
                mismatch("ImportTarget::FolderOnly or ImportTarget::Layer")
            }
        },
        ShareBody::Defaults(_) => match target {
            ImportTarget::FolderOnly | ImportTarget::WorkspaceDefaults => Ok(()),
            ImportTarget::Layer(_) | ImportTarget::Chart { .. } | ImportTarget::WorkspaceLayout => {
                mismatch("ImportTarget::FolderOnly or ImportTarget::WorkspaceDefaults")
            }
        },
        ShareBody::StudySet(_) => match target {
            ImportTarget::Chart { .. } => Ok(()),
            ImportTarget::FolderOnly
            | ImportTarget::Layer(_)
            | ImportTarget::WorkspaceDefaults
            | ImportTarget::WorkspaceLayout => mismatch("ImportTarget::Chart"),
        },
        ShareBody::Layout(_) => match target {
            ImportTarget::WorkspaceLayout => Ok(()),
            ImportTarget::FolderOnly
            | ImportTarget::Layer(_)
            | ImportTarget::WorkspaceDefaults
            | ImportTarget::Chart { .. } => mismatch("ImportTarget::WorkspaceLayout"),
        },
        ShareBody::Setup(_) => mismatch("Host::import_setup for setup folders"),
    }
}

fn should_copy_kind(kind: ShareKind) -> bool {
    matches!(
        kind,
        ShareKind::Theme | ShareKind::Overlay | ShareKind::Preset | ShareKind::Defaults
    )
}

fn validate_copy_destination(
    name: &str,
    file: &ShareFile,
    folders: Option<&UserShareFolders>,
) -> Result<(), ShareImportError> {
    let Some(folders) = folders else {
        return Ok(());
    };
    if !should_copy_kind(file.kind()) {
        return Ok(());
    }
    let _dest = folders
        .destination_for(name, file)
        .map_err(ShareImportError::Copy)?;
    Ok(())
}

fn validate_setup_destinations(
    setup: &ReadSetup,
    folders: Option<&UserShareFolders>,
) -> Result<(), ShareImportError> {
    let Some(folders) = folders else {
        return Ok(());
    };
    for named in setup
        .theme
        .iter()
        .chain(&setup.overlays)
        .chain(&setup.defaults)
        .chain(&setup.presets)
    {
        let _dest = folders
            .destination_for(&named.name, &named.file)
            .map_err(ShareImportError::Copy)?;
    }
    Ok(())
}

fn copy_if_requested(
    host: &Host,
    name: &str,
    file: &ShareFile,
    folders: Option<&UserShareFolders>,
) -> Result<Option<PathBuf>, ShareImportError> {
    let Some(folders) = folders else {
        return Ok(None);
    };
    if !should_copy_kind(file.kind()) {
        return Ok(None);
    }
    folders
        .copy_share(name, file, |id| host.schema_of(id).ok())
        .map(Some)
        .map_err(ShareImportError::Copy)
}

fn copy_setup_files(
    host: &Host,
    setup: &ReadSetup,
    folders: Option<&UserShareFolders>,
    copied: &mut Vec<PathBuf>,
) -> Result<(), ShareImportError> {
    let Some(folders) = folders else {
        return Ok(());
    };
    let copy_one = |named: &NamedShare, out: &mut Vec<PathBuf>| -> Result<(), ShareImportError> {
        let dest = folders
            .copy_share(&named.name, &named.file, |id| host.schema_of(id).ok())
            .map_err(ShareImportError::Copy)?;
        out.push(dest);
        Ok(())
    };
    if let Some(theme) = &setup.theme {
        copy_one(theme, copied)?;
    }
    for overlay in &setup.overlays {
        copy_one(overlay, copied)?;
    }
    if let Some(defaults) = &setup.defaults {
        copy_one(defaults, copied)?;
    }
    for preset in &setup.presets {
        copy_one(preset, copied)?;
    }
    Ok(())
}

fn import_label(name: &str, file: &ShareFile) -> String {
    let display = file.header.about.name.as_deref().unwrap_or(name);
    format!("Import {} \"{display}\"", file.kind())
}
