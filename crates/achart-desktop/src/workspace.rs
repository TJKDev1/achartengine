//! Opening and saving a workspace: a folder holding `workspace.json` and each plugin's store
//! (ADR 0010, ADR 0035, ADR 0055).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{error, fmt};

use achart_core::{
    ChartId, DroppedDrawing, HistoryDropped, LoadError, NodeId, SavedGraph, SeriesId,
    SettingsLayer, Unbuilt, Unconnected, Unplaced,
};
use achart_workspace::{
    FORMAT_VERSION, MissingPanes, ReadError, ReadWarning, ReadWorkspace, SavedWindow, WindowsError,
    Workspace, check_workspace,
};

use crate::host::factory::LoadReport;
use crate::settings::{backup_path, keep_original};
use crate::storage::{STORE_FILE, names_a_plugin, write_synced};
use crate::{Host, LayerTarget, TargetScope, Variant};

/// The file in a workspace's folder that holds the graph and the windows.
pub const WORKSPACE_FILE: &str = "workspace.json";
/// The folder in a workspace's folder that holds each plugin's store.
pub const PLUGINS_FOLDER: &str = "plugins";

/// One layer upgraded on open or reload, including implicit layers read from nodes and series.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerMigration {
    /// Which plugin and rule changed.
    pub target: LayerTarget,
    /// The settings version before this migration.
    pub from: u32,
    /// The installed settings version.
    pub to: u32,
    /// Each value the migration lost, in migration order.
    pub dropped: Vec<achart_host::Dropped>,
}

/// What [`Host::open_workspace`] found besides the graph, which the host now runs.
#[derive(Debug)]
pub struct Opened {
    /// The windows, each with its key and its charts, which
    /// [`Windows::restore`](crate::Windows::restore) opens. Their keys are the graph's windows
    /// and their charts the graph's charts. Empty if the workspace was saved without a chart.
    pub windows: Vec<SavedWindow>,
    /// Nodes given their own settings layer from a description saved before format version 6,
    /// in node order (ADR 0062). When nonempty, report these nodes and mark the workspace
    /// unsaved: opening it wrote nothing to disk.
    pub seeded_layers: Vec<NodeId>,
    /// Layers upgraded before the graph loaded, including inactive rules.
    pub migrated_layers: Vec<LayerMigration>,
    /// Nodes whose cached settings or settings version changed, in node order.
    pub rewritten_nodes: Vec<NodeId>,
    /// Series whose cached settings or settings version changed, in series order.
    pub rewritten_series: Vec<SeriesId>,
    /// The nodes the host couldn't build, such as those of a plugin that isn't loaded. Their
    /// ids stay empty, and each save keeps them.
    pub unbuilt: Vec<Unbuilt>,
    /// The connections the graph refused, those to or from an unbuilt node among them.
    pub unconnected: Vec<Unconnected>,
    /// Why the saved undo history was dropped, if it was
    /// ([`achart_core::Loaded::history_dropped`]): the graph didn't load whole, the history
    /// didn't fit it, or it names a plugin's old settings version.
    pub history_dropped: Option<HistoryDropped>,
    /// The series' placements the open dropped: first those on a pane their chart's layout
    /// doesn't have ([`Workspace::drop_missing_panes`]), then those whose chart wasn't saved
    /// ([`achart_core::Loaded::unplaced`]), each in the order of the series and of each series'
    /// placements (ADR 0065, ADR 0066).
    pub unplaced: Vec<Unplaced>,
    /// The drawings the open dropped: first those on a pane their chart's layout doesn't have
    /// ([`Workspace::drop_missing_panes`]), then those whose chart wasn't saved
    /// ([`achart_core::Loaded::dropped_drawings`]), each in drawing order (#421).
    pub dropped_drawings: Vec<DroppedDrawing>,
    /// The graph's charts no window's layout has, in order of id, which no window shows
    /// ([`Workspace::unshown_charts`]). A version 6 file keeps its own graph charts beside layouts
    /// whose charts the conversion numbers again unless they pair up (ADR 0066). The app can put
    /// them in a window or close them.
    pub unshown: Vec<ChartId>,
    /// Parts of `workspace.json` that didn't fit and were read as defaults, such as a chart's
    /// viewport whose range was empty ([`ReadWorkspace::warnings`], #369).
    pub warnings: Vec<ReadWarning>,
}

impl Opened {
    /// Whether the app should mark the workspace unsaved for settings changes on open.
    #[must_use]
    pub fn settings_changed(&self) -> bool {
        !self.seeded_layers.is_empty()
            || !self.migrated_layers.is_empty()
            || !self.rewritten_nodes.is_empty()
            || !self.rewritten_series.is_empty()
            || matches!(
                self.history_dropped,
                Some(HistoryDropped::SettingsVersion { .. })
            )
    }
}

/// What a saved workspace holds, for a row in a list of workspaces, as
/// [`Host::workspace_summary`] reads it without opening the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceSummary {
    /// The name of the workspace's folder, with any part that isn't UTF-8 replaced, or the
    /// whole path when it ends in no name, as `foo/..` does.
    pub name: String,
    /// How many charts the workspace's graph has, counting those no window shows, which
    /// opening it reports in [`Opened::unshown`].
    pub charts: usize,
    /// How many windows the workspace has.
    pub windows: usize,
    /// When `workspace.json` was last written, or `None` if the system doesn't say.
    pub saved: Option<SystemTime>,
}

/// Why a workspace couldn't be opened or saved.
#[derive(Debug)]
pub enum WorkspaceError {
    /// A file or folder couldn't be read, written or listed.
    Io {
        /// The file or folder.
        path: PathBuf,
        /// What the system reported.
        error: io::Error,
    },
    /// `workspace.json` has a format version above [`FORMAT_VERSION`], written by a newer engine.
    /// Leave the file and its folder untouched and don't save into it: saving would overwrite
    /// `workspace.json` with what this engine reads and drop stores of plugins this session
    /// doesn't run.
    Newer {
        /// The format version the file has.
        version: u64,
    },
    /// `workspace.json` is damaged: it isn't JSON, its format version is 0, or a field or layout
    /// doesn't fit.
    Read(ReadError),
    /// The saved graph's node ids are out of order or too high, or a chart is in a window it
    /// doesn't have.
    Load(LoadError),
    /// The windows to save break a rule of [`check_workspace`], so `workspace.json` wouldn't
    /// read back.
    Windows(WindowsError),
    /// The palette previews a plugin on a chart, which a save would write as if it were added.
    /// Nothing was written. Take the preview back with
    /// [`PaletteLayer::before_outside_edit`](crate::PaletteLayer::before_outside_edit) first.
    Previewing,
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Newer { version } => write!(
                f,
                "workspace.json has format version {version}, and this engine reads format \
                 versions up to {FORMAT_VERSION}"
            ),
            Self::Read(error) => write!(f, "{error}"),
            Self::Load(error) => write!(f, "can't load the graph: {error}"),
            Self::Windows(error) => write!(f, "can't save the windows: {error}"),
            Self::Previewing => f.write_str("can't save while the palette previews a plugin"),
        }
    }
}

impl error::Error for WorkspaceError {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            Self::Newer { .. } | Self::Previewing => None,
            Self::Read(error) => Some(error),
            Self::Load(error) => Some(error),
            Self::Windows(error) => Some(error),
        }
    }
}

/// What isn't running in the graph and is put back on each save: the nodes and connections the
/// latest open left out (ADR 0035) or an undo of an unloaded plugin's removal kept unbuilt
/// (ADR 0074).
#[derive(Debug, Default)]
pub(crate) struct LeftOut {
    unbuilt: Vec<Unbuilt>,
    unconnected: Vec<Unconnected>,
}

impl LeftOut {
    pub(crate) fn unbuilt(&self) -> &[Unbuilt] {
        &self.unbuilt
    }

    pub(crate) fn unconnected(&self) -> &[Unconnected] {
        &self.unconnected
    }

    pub(crate) fn parts_mut(&mut self) -> (&mut Vec<Unbuilt>, &mut Vec<Unconnected>) {
        (&mut self.unbuilt, &mut self.unconnected)
    }
}

/// The last file opened or saved. A plugin can load after the workspace, so we check
/// for losses when saving, once we know which layers changed version.
#[derive(Default)]
pub(crate) struct WorkspaceFile {
    folder: PathBuf,
    bytes: Vec<u8>,
    layers: BTreeMap<Vec<u8>, SettingsLayer>,
    // A saved node or series can carry its settings directly, without a separate layer.
    implicit_versions: BTreeMap<Vec<u8>, u32>,
    // Losses on open still need a backup if the user later removes the layer or plugin.
    lost: BTreeMap<Vec<u8>, (String, u32)>,
    // Schema versions that would drop values from the saved layer at each key.
    lossy_upgrades: BTreeMap<Vec<u8>, BTreeSet<u32>>,
    backups: Vec<PathBuf>,
}

impl WorkspaceFile {
    pub(crate) fn record_upgrade(&mut self, changes: &[LayerMigration]) {
        // The live version can be ahead of the file. A rule or node created since
        // the last save has nothing to back up.
        for change in changes.iter().filter(|change| !change.dropped.is_empty()) {
            let key = change.target.key();
            let saved = self
                .layers
                .get(&key)
                .map(|layer| layer.version)
                .or_else(|| self.implicit_versions.get(&key).copied());
            if let Some(version) = saved {
                self.lost
                    .entry(key)
                    .or_insert_with(|| (change.target.plugin.clone(), version));
            }
        }
    }

    pub(crate) fn saved_layer(&self, key: &[u8]) -> Option<&SettingsLayer> {
        self.layers.get(key)
    }
}

// Use the same keys as explicit layers, including the plugin and the node or series id.
fn implicit_settings(graph: &SavedGraph) -> impl Iterator<Item = (Vec<u8>, (u32, &[u8]))> {
    let nodes = graph.nodes.iter().map(|node| {
        let target = LayerTarget {
            plugin: node.description.kind.clone(),
            scope: TargetScope::Node(node.id),
            variant: Variant::All,
        };
        (
            target.key(),
            (
                node.description.settings_version,
                node.description.settings.as_slice(),
            ),
        )
    });
    let series = graph.series.iter().filter_map(|entry| {
        let version = entry.series.settings_version?;
        let target = LayerTarget {
            plugin: entry.series.kind.clone(),
            scope: TargetScope::Series(entry.id),
            variant: Variant::All,
        };
        Some((target.key(), (version, entry.series.settings.as_slice())))
    });
    nodes
        .chain(series)
        .filter(|(key, _)| !graph.layers.contains_key(key))
}

fn saved_versions(graph: &SavedGraph) -> BTreeMap<Vec<u8>, u32> {
    implicit_settings(graph)
        .map(|(key, (version, _))| (key, version))
        .collect()
}

fn losses_on_open(changes: &[LayerMigration]) -> BTreeMap<Vec<u8>, (String, u32)> {
    changes
        .iter()
        .filter(|change| !change.dropped.is_empty())
        .map(|change| {
            (
                change.target.key(),
                (change.target.plugin.clone(), change.from),
            )
        })
        .collect()
}

/// A previous save may already have protected other rules of this plugin. Reuse its
/// original only if it also holds every layer this save would lose, byte for byte.
fn covers_layers(path: &Path, source: &[u8], layers: &[(&[u8], Option<&SettingsLayer>)]) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(read) = Workspace::from_json(&text) else {
        return false;
    };
    let backup = &read.workspace.graph;
    let mut implicit = Vec::new();
    for &(key, old) in layers {
        if let Some(layer) = old {
            if backup.layers.get(key) != Some(layer) {
                return false;
            }
        } else {
            implicit.push(key);
        }
    }
    if implicit.is_empty() {
        return true;
    }
    // Other rules may have changed since the first backup. Compare the original
    // descriptions only on a name collision, without retaining another copy in memory.
    let Ok(text) = std::str::from_utf8(source) else {
        return false;
    };
    let Ok(original) = Workspace::from_json(text) else {
        return false;
    };
    let before: BTreeMap<_, _> = implicit_settings(&original.workspace.graph).collect();
    let kept: BTreeMap<_, _> = implicit_settings(backup).collect();
    implicit.into_iter().all(|key| {
        before
            .get(key)
            .is_some_and(|settings| kept.get(key) == Some(settings))
    })
}

impl Host {
    /// Copies of the original workspace kept by the last save, in plugin and settings
    /// version order. Opening a workspace or saving without a loss clears the list.
    #[must_use]
    pub fn workspace_migration_backups(&self) -> &[PathBuf] {
        &self.workspace_file.backups
    }

    pub(crate) fn remember_workspace_losses(&mut self, plugin: &str) {
        let Ok(schema) = self.schema_of(plugin) else {
            return;
        };
        let version = schema.version;
        // An edit may be undone now and redone after unload. Check the original
        // layers here and let the graph at save time decide which upgrades survived.
        let mut keys = Vec::new();
        for (key, old) in &self.workspace_file.layers {
            if let Some(target) = LayerTarget::from_key(key, old.scope)
                && target.plugin == plugin
                && target.migration_drops_values(schema, old)
            {
                keys.push(key.clone());
            }
        }
        for key in keys {
            self.workspace_file
                .lossy_upgrades
                .entry(key)
                .or_default()
                .insert(version);
        }
    }

    fn keep_workspace(
        &self,
        folder: &Path,
        graph: &SavedGraph,
    ) -> Result<Vec<PathBuf>, WorkspaceError> {
        let source = &self.workspace_file;
        let mut losses = BTreeMap::<_, Vec<_>>::new();
        for (key, group) in &source.lost {
            let layers = losses.entry(group.clone()).or_default();
            // A missing layer means the saved description holds the values.
            layers.push((key.as_slice(), source.layers.get(key)));
        }
        for (key, old) in &source.layers {
            if source.lost.contains_key(key) {
                continue;
            }
            let Some(new) = graph.layers.get(key) else {
                continue;
            };
            // Skip ordinary saves without decoding the layer. The resolver distinguishes
            // migrations that drop values from layers waiting for a newer plugin.
            if old.version == new.version {
                continue;
            }
            let Some(target) = LayerTarget::from_key(key, old.scope) else {
                continue;
            };
            let remembered = source
                .lossy_upgrades
                .get(key)
                .is_some_and(|versions| versions.contains(&new.version));
            if remembered
                || self.schema_of(&target.plugin).is_ok_and(|schema| {
                    schema.version == new.version && target.migration_drops_values(schema, old)
                })
            {
                losses
                    .entry((target.plugin, old.version))
                    .or_default()
                    .push((key.as_slice(), Some(old)));
            }
        }
        let mut backups = Vec::new();
        for ((plugin, version), layers) in losses {
            let path = backup_path(
                &folder.join(WORKSPACE_FILE),
                &format!("{plugin}-v{version}"),
            );
            if let Err(error) = keep_original(&path, &source.bytes)
                && (error.kind() != io::ErrorKind::AlreadyExists
                    || !covers_layers(&path, &source.bytes, &layers))
            {
                return Err(WorkspaceError::Io { path, error });
            }
            backups.push(path);
        }
        Ok(backups)
    }

    /// Opens the workspace in `folder` in place of the graph the host runs, and returns its
    /// windows with what it couldn't load.
    ///
    /// The plugins its nodes run have to be loaded first. The graph is rebuilt through the
    /// host's factory with each node's saved id, settings and connections, its drawings and
    /// its undo history, so stepping it at the same times as the saved graph gives the same
    /// outputs. Its outputs start empty: its sources bring their data in again. Plugins keep
    /// their stores in the workspace's `plugins` folder from now on, and the workspace's saved
    /// shell states replace [`Host::shell_states`]. An active shell, running or failed, starts
    /// again with its state from the workspace, or `None` if the workspace has none for it, so
    /// the next save doesn't write the previous workspace's state over it (#309).
    ///
    /// Before loading, the host upgrades settings layers and resolves node descriptions
    /// and series with a known settings version.
    /// Use [`Opened::settings_changed`] to mark the workspace unsaved and
    /// [`Opened::migrated_layers`] to report dropped values. Opening writes nothing.
    ///
    /// The journal starts again with the load, so take the old graph's with
    /// [`take_journal`](Self::take_journal) first if the app keeps it. Edits the app makes to
    /// fix what it opened go in a [repair](achart_core::Graph::begin_repair), so the first undo
    /// takes back the latest step the workspace saved. The repair has to start before any
    /// other edit, group or step after the open, such as adding a source the workspace lacks,
    /// or the graph refuses it; such an edit can go inside the repair instead.
    ///
    /// # Errors
    ///
    /// [`WorkspaceError::Io`] if `workspace.json` can't be read, [`WorkspaceError::Newer`] if
    /// `workspace.json` has a format version above [`FORMAT_VERSION`], [`WorkspaceError::Read`]
    /// if `workspace.json` is damaged (including bad JSON, version 0, or a missing or malformed
    /// field), and [`WorkspaceError::Load`] if its node ids are out of order or too high.
    ///
    /// On any error, the host keeps running the graph it ran before, with the stores it had, and
    /// leaves `folder` untouched. When opening returns [`WorkspaceError::Newer`], leave the file
    /// and its folder as they are and don't save into it: saving would overwrite `workspace.json`
    /// with what this engine understands and drop stores of plugins this session doesn't run.
    ///
    /// A series' placement whose chart or pane is gone is dropped and listed in
    /// [`Opened::unplaced`] (ADR 0065, ADR 0066), and a drawing whose chart or pane is gone in
    /// [`Opened::dropped_drawings`] (#421). A chart's viewport object that doesn't fit reads as
    /// `None` (showing every row) and is listed in [`Opened::warnings`] (#369). A file of an
    /// older format version opens as version 7 reads it: each of its layouts becomes a graph
    /// window's, and each of their charts a new chart of the graph.
    pub fn open_workspace(&mut self, folder: &Path) -> Result<Opened, WorkspaceError> {
        let path = folder.join(WORKSPACE_FILE);
        let text = fs::read_to_string(&path).map_err(|error| WorkspaceError::Io { path, error })?;
        let (version, read) = Workspace::from_json_with_version(&text).map_err(read_error)?;
        let ReadWorkspace {
            mut workspace,
            warnings,
        } = read;
        let source_layers = workspace.graph.layers.clone();
        let implicit_versions = saved_versions(&workspace.graph);
        let legacy = version < 6;
        let seeded_layers = if legacy {
            self.seed_node_layers(&mut workspace.graph)
        } else {
            Vec::new()
        };
        let layer_history = self.check_layer_history(&mut workspace.graph);
        let (migrated_layers, rewritten_nodes, rewritten_series) =
            self.migrate_workspace(&mut workspace.graph, legacy);
        let MissingPanes {
            placements: mut unplaced,
            drawings: mut dropped_drawings,
        } = workspace.drop_missing_panes();
        let unshown = workspace.unshown_charts();
        let source = workspace_folder(folder)?;
        let report = self.load_with_stores(folder, &workspace.graph)?;
        unplaced.extend(report.unplaced);
        dropped_drawings.extend(report.dropped_drawings);
        self.left_out = LeftOut {
            unbuilt: report.unbuilt.clone(),
            unconnected: report.unconnected.clone(),
        };
        self.workspace_file = WorkspaceFile {
            folder: source,
            bytes: text.into_bytes(),
            layers: source_layers,
            implicit_versions,
            lost: losses_on_open(&migrated_layers),
            ..WorkspaceFile::default()
        };
        self.load_upgrades.clear();
        self.set_shell_states(workspace.shells);
        let _restarted = self.restart_shell_in_place();
        Ok(Opened {
            windows: workspace.windows,
            seeded_layers,
            migrated_layers,
            rewritten_nodes,
            rewritten_series,
            unbuilt: report.unbuilt,
            unconnected: report.unconnected,
            history_dropped: report.history_dropped.or(layer_history),
            unplaced,
            dropped_drawings,
            unshown,
            warnings,
        })
    }

    fn load_with_stores(
        &mut self,
        folder: &Path,
        graph: &SavedGraph,
    ) -> Result<LoadReport, WorkspaceError> {
        let stores = self.storage.borrow().folder().to_path_buf();
        self.storage
            .borrow_mut()
            .switch_to(folder.join(PLUGINS_FOLDER));
        self.run_loaded(graph).map_err(|error| {
            self.storage.borrow_mut().switch_to(stores);
            WorkspaceError::Load(error)
        })
    }

    /// What the workspace in `folder` holds, read from its `workspace.json` without opening it,
    /// for a row in a list of workspaces (#734).
    ///
    /// It loads no plugin, runs nothing and writes nothing: a file in an older format version
    /// is converted in memory, as [`open_workspace`](Self::open_workspace) does, and not
    /// written back. It takes no `self`, so the app can summarise any folder, including ones it
    /// hasn't opened. It doesn't load the graph, so a summary doesn't promise the workspace
    /// opens: one whose node ids are out of order still fails to open with
    /// [`WorkspaceError::Load`].
    ///
    /// # Errors
    ///
    /// [`WorkspaceError::Io`] if `workspace.json` is missing or can't be read,
    /// [`WorkspaceError::Newer`] if it has a format version above [`FORMAT_VERSION`], and
    /// [`WorkspaceError::Read`] if it is damaged, as for [`open_workspace`](Self::open_workspace).
    pub fn workspace_summary(folder: &Path) -> Result<WorkspaceSummary, WorkspaceError> {
        let path = folder.join(WORKSPACE_FILE);
        let io_error = |error| WorkspaceError::Io {
            path: path.clone(),
            error,
        };
        // One open file gives both the text and its time, so a save that renames a new file
        // over it between the two can't mix one file's counts with another's time.
        let mut file = File::open(&path).map_err(io_error)?;
        let text = io::read_to_string(&mut file).map_err(io_error)?;
        let saved = file.metadata().and_then(|meta| meta.modified()).ok();
        let ReadWorkspace { workspace, .. } = Workspace::from_json(&text).map_err(read_error)?;
        let name = folder.file_name().map_or_else(
            || folder.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        Ok(WorkspaceSummary {
            name,
            charts: workspace.graph.charts.len(),
            windows: workspace.windows.len(),
            saved,
        })
    }

    /// Saves the graph and `windows` as the workspace in `folder`, creating the folder if it's
    /// missing.
    ///
    /// First the running shell is asked for Save, as [`Host::save_shell_state`] does: if Save
    /// fails, the shell's previous state is saved instead (#309).
    ///
    /// `workspace.json` gets the graph's nodes, connections, drawings, windows, charts, owners,
    /// series, settings layers and undo history, with the nodes and connections kept out of the
    /// graph — those the latest [open](Self::open_workspace) couldn't load and those
    /// [`Host::undo`] put in [`unbuilt_nodes`](Self::unbuilt_nodes) /
    /// [`unconnected`](Self::unconnected) after [`Host::unload_plugin`] — `windows`, as
    /// [`Windows::saved`](crate::Windows::saved) gives them, and the session's saved shell states
    /// ([`Host::shell_states`]).
    /// Each window's panels are the nodes the graph's owners put in it now, whatever `windows`
    /// lists, and a window with no chart whose panels have all gone is left out, since it would
    /// show nothing. Each plugin's store is copied into the workspace's `plugins` folder, so the
    /// workspace opens with the stores the graph ran with, and the host keeps the stores there from
    /// now on, as a save-as does. Saving to the folder the stores are in writes each again in
    /// place.
    ///
    /// When a layer moves to the installed schema's version and migration drops values,
    /// saving over the source keeps the original beside it, even if the plugin has since
    /// unloaded. See [`Self::workspace_migration_backups`].
    ///
    /// Every file is written beside the one it replaces and flushed to disk before any is renamed
    /// over its old file, `workspace.json` last. Only then are the stores in `plugins` of plugins
    /// that have none in the session deleted. So a save that fails while writing, such as on a full
    /// disk, leaves the workspace and stores unchanged but may leave completed backups.
    /// A crash leaves at worst new stores beside the old
    /// `workspace.json`, never a missing store.
    ///
    /// # Errors
    ///
    /// [`WorkspaceError::Previewing`] while the palette previews a plugin,
    /// [`WorkspaceError::Windows`] if `windows` break a rule of [`check_workspace`], such as a key
    /// at the bound, before anything is written, and [`WorkspaceError::Io`] if a file or folder
    /// can't be read, written, renamed or deleted. The host keeps its stores where they were unless
    /// every file was renamed into place.
    pub fn save_workspace(
        &mut self,
        folder: &Path,
        windows: &[SavedWindow],
    ) -> Result<(), WorkspaceError> {
        if self.previewing {
            return Err(WorkspaceError::Previewing);
        }
        let _saved = self.save_shell_state();
        let mut graph = self.graph().save();
        graph.keep_unbuilt(&self.left_out.unbuilt, &self.left_out.unconnected);
        let mut workspace = Workspace {
            graph,
            windows: windows.to_vec(),
            shells: self.shell_states().clone(),
        };
        // `Windows` keeps the panels it was restored with, and the graph's edits since may
        // have moved or removed them. The owners are the record (ADR 0066).
        workspace.take_panels_from_owners();
        check_workspace(&workspace).map_err(WorkspaceError::Windows)?;
        let plugins = folder.join(PLUGINS_FOLDER);
        let stores = self.storage.borrow().folder().to_path_buf();
        let copied = plugins_with_stores(&stores)?;
        let mut files = Vec::new();
        for plugin in &copied {
            let source = stores.join(plugin).join(STORE_FILE);
            let bytes = fs::read(&source).map_err(|error| WorkspaceError::Io {
                path: source,
                error,
            })?;
            files.push((plugins.join(plugin).join(STORE_FILE), bytes));
        }
        files.push((
            folder.join(WORKSPACE_FILE),
            workspace.to_json().into_bytes(),
        ));
        let (destination, backups) = replace_files(&files, || {
            let destination = workspace_folder(folder)?;
            let backups = if destination == self.workspace_file.folder {
                self.keep_workspace(folder, &workspace.graph)?
            } else {
                Vec::new()
            };
            Ok((destination, backups))
        })?;
        // Saving with an edit undone leaves the original layer at risk on redo.
        let mut lossy_upgrades = std::mem::take(&mut self.workspace_file.lossy_upgrades);
        lossy_upgrades.retain(|key, _| {
            self.workspace_file.layers.get(key) == workspace.graph.layers.get(key)
        });
        self.workspace_file = WorkspaceFile {
            folder: destination,
            lossy_upgrades,
            bytes: files.pop().map_or_else(Vec::new, |(_, bytes)| bytes),
            implicit_versions: saved_versions(&workspace.graph),
            layers: workspace.graph.layers,
            lost: BTreeMap::new(),
            backups,
        };
        self.storage.borrow_mut().switch_to(plugins.clone());
        for plugin in plugins_with_stores(&plugins)? {
            if !copied.contains(&plugin) {
                let path = plugins.join(plugin).join(STORE_FILE);
                fs::remove_file(&path).map_err(|error| WorkspaceError::Io { path, error })?;
            }
        }
        Ok(())
    }
}

/// Turns a `workspace.json` read error into [`WorkspaceError::Newer`] if its version is above
/// [`FORMAT_VERSION`], or [`WorkspaceError::Read`] otherwise.
fn read_error(error: ReadError) -> WorkspaceError {
    match newer_version(&error) {
        Some(version) => WorkspaceError::Newer { version },
        None => WorkspaceError::Read(error),
    }
}

/// The version of a workspace above [`FORMAT_VERSION`], or `None` for any other error. A damaged
/// file, including version 0, has none.
pub(crate) fn newer_version(error: &ReadError) -> Option<u64> {
    match *error {
        ReadError::UnknownVersion { version } if version > FORMAT_VERSION => Some(version),
        ReadError::Syntax(_)
        | ReadError::UnknownVersion { .. }
        | ReadError::Field { .. }
        | ReadError::Panes(_)
        | ReadError::Layout(_)
        | ReadError::Windows(_) => None,
    }
}

/// The plugins under `folder` that have a store, in order. None if `folder` doesn't exist.
///
/// Only a folder named after a plugin id with a store file in it counts, and neither may be a
/// link, so a workspace from elsewhere can't make a save read or delete a file outside it.
fn plugins_with_stores(folder: &Path) -> Result<Vec<String>, WorkspaceError> {
    let listing_failed = |error| WorkspaceError::Io {
        path: folder.to_path_buf(),
        error,
    };
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(listing_failed(error)),
    };
    let mut plugins = Vec::new();
    for entry in entries {
        let entry = entry.map_err(listing_failed)?;
        // `file_type` and `symlink_metadata` don't follow links.
        let is_folder = entry.file_type().map_err(listing_failed)?.is_dir();
        let has_store = || {
            fs::symlink_metadata(entry.path().join(STORE_FILE))
                .is_ok_and(|store| store.file_type().is_file())
        };
        if let Some(name) = entry.file_name().to_str()
            && names_a_plugin(name)
            && is_folder
            && has_store()
        {
            plugins.push(name.to_owned());
        }
    }
    plugins.sort();
    Ok(plugins)
}

/// Compare folders after resolving relative paths and directory symlinks.
fn workspace_folder(folder: &Path) -> Result<PathBuf, WorkspaceError> {
    fs::canonicalize(folder).map_err(|error| WorkspaceError::Io {
        path: folder.to_path_buf(),
        error,
    })
}

/// Writes each of `files` to a file beside it, flushed to disk, and once all are written,
/// renames each over its file in order. If one can't be written, the ones written are removed
/// and no file is replaced.
///
/// Without the flush, a power cut after a rename could leave the file empty, because the file
/// system may write the rename before the data.
fn replace_files<T>(
    files: &[(PathBuf, Vec<u8>)],
    before_rename: impl FnOnce() -> Result<T, WorkspaceError>,
) -> Result<T, WorkspaceError> {
    let mut written = Vec::new();
    let staged = files.iter().try_for_each(|(path, bytes)| {
        let partial = partial_of(path);
        write_partial(&partial, bytes)?;
        written.push(partial);
        Ok(())
    });
    let kept = staged.and_then(|()| before_rename()).inspect_err(|_| {
        for partial in &written {
            let _ignored = fs::remove_file(partial);
        }
    })?;
    for ((path, _), partial) in files.iter().zip(&written) {
        fs::rename(partial, path).map_err(|error| WorkspaceError::Io {
            path: path.clone(),
            error,
        })?;
    }
    Ok(kept)
}

/// `path` with `.partial` after its name, as [`FileStorage`](crate::FileStorage) names the file
/// it writes a store to first.
fn partial_of(path: &Path) -> PathBuf {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".partial");
    PathBuf::from(partial)
}

/// Writes `bytes` to `partial` and waits until they're on disk, creating its folder first.
fn write_partial(partial: &Path, bytes: &[u8]) -> Result<(), WorkspaceError> {
    let failed = |error| WorkspaceError::Io {
        path: partial.to_path_buf(),
        error,
    };
    if let Some(folder) = partial.parent() {
        fs::create_dir_all(folder).map_err(failed)?;
    }
    write_synced(partial, bytes).map_err(failed)
}

#[cfg(test)]
mod tests;
